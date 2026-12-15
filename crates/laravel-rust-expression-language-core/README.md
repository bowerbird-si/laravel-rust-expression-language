# laravel-rust-expression-language-core

Rust port of [`symfony/expression-language`](https://github.com/symfony/expression-language): parse, lint and evaluate expressions independently of the Laravel framework.

Community package, not affiliated with Laravel.

```rust
use laravel_rust_expression_language_core::{Error, ExpressionLanguage, Value, Variables};

fn main() -> Result<(), Error> {
    let language = ExpressionLanguage::new();
    let result = language.evaluate("min(6, 2 * 2)", &Variables::new())?;
    assert_eq!(result, Value::Int(4));
    Ok(())
}
```

The evaluator accepts UTF-8 strings and uses the Rust `regex` engine for `matches`.
PHP byte strings containing invalid UTF-8 use replacement characters. PCRE features such
as backreferences and lookaround produce syntax errors. Object equality uses accessor identity.
