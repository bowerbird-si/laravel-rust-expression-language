# Troubleshooting

Diagnose each `Error` variant, common Laravel integration issues, and recurring questions about expression syntax and limits.

## Error variants

| Error | Cause | Fix |
| --- | --- | --- |
| `Error::Syntax` | Invalid token, unclosed bracket or comment, unknown variable or function, invalid `matches` regex, or nesting depth over `max_nesting_depth`. | Inspect `error.to_string()` (includes cursor position and Levenshtein suggestions such as `Did you mean "..."?`). Register missing functions or pass the variable in `Variables` / `Names`. |
| `Error::Runtime` | Reading a property or method on a non-object, calling an unlisted method, indexing a non-array, or accessing a disallowed constant or enum. | Expose the member on `SimpleObject` / `ObjectAccessor`, add the constant pattern to `ConstantFunctionProvider`, or guard nullable paths with `?.` and `??`. |
| `Error::DivisionByZero` | Evaluating `/` or `%` with a zero divisor (`0` or `0.0`). | Guard the divisor in the expression (`divisor != 0 ? total / divisor : 0`) or handle `Error::DivisionByZero` in Rust. |
| `Error::Logic` | Calling `register()`, `add_function()`, or `register_provider()` after `parse()`, `lint()`, or `evaluate()` has already run on that `ExpressionLanguage`. | Register all functions and providers up front (or via `ExpressionLanguage::builder()` / `ExpressionLanguageServiceProvider`). |
| `Error::Type` | Wrong argument count or type passed to `min()`, `max()`, `count()`, `constant()`, `enum()`, or a custom function, or passing a non-enum constant to `enum()`. | Verify argument types in `Variables` and ensure `enum()` only targets `Value::Enum` entries. |
| `Error::InvalidArgument` | Passing `max_nesting_depth == 0` to `Limits::validate()` / `ExpressionLanguageConfig::validate()`, or passing a bare class name without `::*` to `ConstantFunctionProvider::new()`. | Set `max_nesting_depth` to at least `1` and use `"App\\Roles::*"` instead of `"App\\Roles"`. |
| `Error::LimitExceeded` | Expression exceeded one of the `Limits` budgets (`LimitKind::ExpressionLength`, `TokenCount`, `EvalSteps`, `RangeLength`, `StringLength`, `CollectionLength`, `RegexPatternLength`, `RegexSize`, `RegexSubjectLength`). | Match `limit` to see which budget fired. Reject untrusted input or raise the specific field in `Limits` / `EXPRESSION_LANGUAGE_*` when your workload legitimately needs more. |

Reading a missing `SimpleObject` property or a missing `List` or `Map` key yields `Value::Null`. Calling an unregistered method returns `Error::Runtime`.

## Common issues

### `ExpressionRule` rejects an expression that uses a custom function

**Cause:** Either `ExpressionLanguageServiceProvider` was not registered on the `Application`, validation ran outside `app.scope(...)`, or the function was registered on a separate `ExpressionLanguage` instance.

**Fix:** Register the function on `ExpressionLanguageServiceProvider::new().function(...)` and validate inside `app.scope(...)`, or attach the configured instance explicitly with `ExpressionRule::new().with_language(language)`.

### `Application::boot()` fails with an invalid configuration error

**Cause:** `EXPRESSION_LANGUAGE_MAX_NESTING_DEPTH` was set to `0` (or `ExpressionLanguageConfig::max_nesting_depth = 0`).

**Fix:** Set `EXPRESSION_LANGUAGE_MAX_NESTING_DEPTH` to a positive integer (default `256`).

### `matches` fails with `Error::Syntax` on a pattern that worked in PHP

**Cause:** The pattern uses PCRE backtracking features (such as `(?=...)`, `(?!...)`, or `\1`) that Rust's linear-time `regex` engine intentionally disallows, or omits delimiters (`"^[a-z]+$"` instead of `"/^[a-z]+$/"`).

**Fix:** Wrap the pattern in delimiters (`"/^[a-z]+$/"`) and rewrite lookaround or backreferences as standard regular expressions or combined boolean expressions.

### `constant()` or `enum()` reports "The function ... does not exist"

**Cause:** Unlike Symfony 8.2's deprecated defaults, `constant()` and `enum()` are not registered automatically.

**Fix:** Register a `ConstantFunctionProvider` with explicit allowed patterns and registry entries on your `ExpressionLanguage` builder or `ExpressionLanguageServiceProvider`.
