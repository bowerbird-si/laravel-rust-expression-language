# Migrating from PHP

Map `symfony/expression-language` calls to Rust equivalents and review every deliberate difference before migrating existing rules.

## Side-by-side example

PHP (`symfony/expression-language`):

```php
use Symfony\Component\ExpressionLanguage\ExpressionLanguage;

$language = new ExpressionLanguage();
$language->register(
    'lower',
    static fn (string $s): string => sprintf('strtolower(%s)', $s),
    static fn (array $vars, string $s): string => strtolower($s),
);

$result = $language->evaluate('lower(role) in ["admin", "editor"]', ['role' => 'ADMIN']);
```

Rust (`laravel-rust-expression-language`):

```rust
use laravel_rust_expression_language::{Error, ExpressionFunction, ExpressionLanguage, Value, Variables};

fn check_role() -> Result<Value, Error> {
    let mut language = ExpressionLanguage::new();
    language.add_function(ExpressionFunction::new("lower", |_vars, args| match args {
        [Value::String(s)] => Ok(Value::String(s.to_ascii_lowercase())),
        _ => Err(Error::Type {
            message: "lower() expects one string".into(),
        }),
    }))?;

    let variables = Variables::from([("role".into(), Value::String("ADMIN".into()))]);
    language.evaluate("lower(role) in ['admin', 'editor']", &variables)
}
```

## API mapping

| PHP (`symfony/expression-language`) | Rust (`laravel-rust-expression-language`) |
| --- | --- |
| `new ExpressionLanguage($cache, $providers)` | `ExpressionLanguage::new()` or `ExpressionLanguage::builder().cache(...).provider(...).build()` |
| `$el->evaluate($expr, $values)` | `language.evaluate(expr, &variables)` |
| `$el->parse($expr, $names, $flags)` | `language.parse(expr, &names, flags)` |
| `$el->lint($expr, $names, $flags)` | `language.lint(expr, &names, flags)` |
| `$el->register($name, $compiler, $evaluator)` | `language.register(name, evaluator)` |
| `$el->addFunction(new ExpressionFunction(...))` | `language.add_function(ExpressionFunction::new(name, evaluator))` |
| `$el->registerProvider($provider)` | `language.register_provider(&provider)` |
| `Parser::IGNORE_UNKNOWN_VARIABLES` | `ParseFlags::IGNORE_UNKNOWN_VARIABLES` |
| `Parser::IGNORE_UNKNOWN_FUNCTIONS` | `ParseFlags::IGNORE_UNKNOWN_FUNCTIONS` |
| `new ConstantFunctionProvider($allowed)` | `ConstantFunctionProvider::new(allowed, entries)` |
| `$parsed->getNodes()->dump()` | `parsed.nodes().dump()` |
| `Psr\Cache\CacheItemPoolInterface` | `ExpressionCache` trait (`LruExpressionCache` built in) |

## Deliberate differences from PHP

Every `diverged` row in [`parity.toml`](../parity.toml) is listed below with its replacement:

1. **No `compile()` or `Compiler`:** emitting PHP source code has no meaning in Rust. Call `parse()` once to get a `ParsedExpression` and pass `&parsed` to `evaluate()`.
2. **No `CompiledExpressionLanguage` or `dumpCompiled()`:** generating and `require`-ing a PHP file has no meaning in Rust. Pre-parse expressions at startup and reuse cached `ParsedExpression` values across threads.
3. **No `SerializedParsedExpression`:** Rust has no equivalent of PHP `serialize()`/`unserialize()` for parsed expressions; cache parsed ASTs in memory via `ExpressionCache`.
4. **No default unrestricted `constant()` or `enum()`:** Symfony 8.2 deprecated the unrestricted built-ins in favour of `ConstantFunctionProvider`. Register `ConstantFunctionProvider::new(allowed, entries)` explicitly when expressions need named constants or enums.
5. **No `ExpressionFunction::fromPhp()`:** Rust has no runtime PHP function table. Register typed closures with `ExpressionFunction::new()` or `ExpressionLanguage::register()`.

6. **Token stream inspection:** Use `TokenStream::tokens()`, `is_eof()`, and `expression()` to inspect tokens. The parser owns cursor stepping. To perform the equivalent of `Token::test()`, inspect the token's kind and value.
7. **AST inspection:** Use `ParsedExpression::nodes()` and `Node::dump()` to inspect the parsed tree. Use `parse()` to construct trees with the nesting and destruction guarantees of the arena-backed AST.

## Migration traps

- **`matches` returns an integer (`1` or `0`), not a boolean:** this matches PHP `preg_match`. Use `result.is_truthy()` or compare against `Value::Int(1)` when inspecting the raw return value.
- **Linear-time regexes only:** PCRE patterns that rely on lookaround (`(?=...)`) or backreferences (`\1`) are rejected with `Error::Syntax` by Rust's `regex` engine. Rewrite those patterns using standard regular expressions or split the check with `and` / `not`.
- **Regex modifiers and anchors:** `matches` supports `i`, `m`, `s`, `x`, `u`, `U`, `D`, and `A`. Without `D` or `m`, an unescaped `$` outside a class must end an alternative. Inline `m` and `x` with such an assertion return `Error::Syntax`. See [regex matching](syntax-and-operators.md#regex-matching-matches).
- **UTF-8 strings:** Byte operations such as bitwise string operators replace invalid UTF-8 with `U+FFFD`. Preserve binary data outside the expression when you need exact bytes.
- **Object equality:** Two `Value::Object` values compare equal when they share the same accessor instance.
- **Arrays and ranges:** Pass `List` or `Map` values for indexing and `count()`. Convert PHP `ArrayAccess` or `Countable` data to a native collection first. The `..` operator accepts numeric endpoints or two single-byte characters. Multi-character nonnumeric endpoints such as `'aa'..'zz'` return `Error::Type`.
- **Objects require explicit exposure:** PHP allows reading any public property or calling any public method on passed objects. In Rust, wrap exposed data in `SimpleObject` or implement `ObjectAccessor`.
- **Resource limits are active by default:** expressions that create huge ranges (`1..100000`) or concatenate over 1 MiB of text return `Error::LimitExceeded` unless you raise the matching field in `Limits` or `ExpressionLanguageConfig`.
