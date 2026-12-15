# Syntax and operators

Reference for literals, operator precedence, string and regex matching, null-safe chains, null coalescing, and AST dumping.

## Literals and comments

- **Booleans and null:** `true`, `TRUE`, `false`, `FALSE`, `null`, `NULL`.
- **Numbers:** integers (`42`, `1_000`), decimals (`0.75`, `.5`, `5.`), and scientific notation (`1.99E+3`, `-.7_189e+10`).
- **Strings:** single-quoted (`'abc'`) or double-quoted (`"a\nb"`), with C-style backslash escapes and preserved literal whitespace inside quotes.
- **Arrays and hashes:** `[1, 2, 3,]` and `{a: 1, "b": 2, 3: 4, (prefix ~ "_key"): 5,}` with optional trailing commas.
- **Comments:** C-style `/* ... */` single-line or multi-line comments. Unclosed comments return `Error::Syntax`.

## Operator precedence

Operators bind from lowest precedence (top) to highest precedence (bottom):

| Precedence | Operators | Associativity | Notes |
| --- | --- | --- | --- |
| Conditional | `? :`, `?:`, `?`, `??` | Right / chained | Short ternary `a ?: b` evaluates `a` once |
| 10 | `or`, `\|\|` | Left | Short-circuits; returns `Value::Bool` |
| 12 | `xor` | Left | Evaluates both sides; returns `Value::Bool` |
| 15 | `and`, `&&` | Left | Short-circuits; returns `Value::Bool` |
| 16 | `\|` | Left | Bitwise OR |
| 17 | `^` | Left | Bitwise XOR |
| 18 | `&` | Left | Bitwise AND |
| 20 | `==`, `===`, `!=`, `!==`, `<`, `<=`, `>`, `>=`, `in`, `not in`, `contains`, `starts with`, `ends with`, `matches` | Left | `in` and `not in` use strict equality |
| 25 | `..`, `<<`, `>>` | Left | `..` builds ascending/descending numeric or single-byte character ranges |
| 30 | `+`, `-` | Left | Integer overflow promotes to `f64` |
| 40 | `~` | Left | String concatenation |
| 50 | `not`, `!` | Unary prefix | Logical negation |
| 60 | `*`, `/`, `%` | Left | Division or modulo by zero returns `Error::DivisionByZero` |
| 200 | `**` | Right | Exponentiation (`2 ** 3 ** 2` equals `512`) |
| 500 | `-`, `+`, `~` | Unary prefix | Numeric sign and bitwise NOT |
| Postfix | `.prop`, `.method()`, `[key]`, `?.prop`, `?.method()`, `?.[key]` | Left | Keyword operator names work after `.` and `?.` |

## Regex matching (`matches`)

`matches` accepts a PHP-style delimited pattern such as `"/^[a-z]+$/i"` or `"#foo/bar#"` with modifiers `i`, `m`, `s`, `x`, `u`, `U`, `D`, and `A`. The `A` modifier anchors the entire pattern at the start of the subject. It returns `Value::Int(1)` on match and `Value::Int(0)` on no match, matching Symfony and PHP `preg_match`.

Patterns run on Rust's linear-time `regex` engine. Invalid delimiters, unknown flags, or backtracking constructs such as lookaround and backreferences return `Error::Syntax`. Oversized patterns, compiled automata, or subjects return `Error::LimitExceeded`.

Without `D` or `m`, an unescaped `$` outside a character class must occur at the end of the pattern or immediately before `|` or `)`. In extended mode, whitespace and comments do not count as tokens. This assertion can also match before a final line feed. A non-terminal `$` or an inline `m` or `x` flag combined with this assertion returns `Error::Syntax`.

## Null-safe and null-coalescing access

- **Null-safe (`?.`, `?.()`, `?.[]`):** when the receiver is `Value::Null`, evaluation short-circuits to `Value::Null` for the remainder of that postfix chain (`foo?.bar.baz` returns `Value::Null` when `foo` is `null`). If an intermediate non-null-safe step yields `null` (such as `foo?.bar.baz` when `foo.bar` is `null`), evaluation returns `Error::Runtime`.
- **Null-coalescing (`??`):** returns the right-hand expression when the left-hand side is `null`, missing, or an unknown top-level variable (`bar ?? "default"`). Falsy non-null values (`false`, `0`, `""`) are preserved. Errors inside method-call receivers (`foo.bar.baz() ?? "default"`) or array-key sub-expressions (`foo[bar.baz] ?? "default"`) still return `Error::Runtime`.

## Linting and AST dump

Use `lint()` to validate syntax without evaluating or caching an expression. Pass `ParseFlags::IGNORE_UNKNOWN_VARIABLES` or `ParseFlags::IGNORE_UNKNOWN_FUNCTIONS` when linting templates whose runtime environment is supplied later.

Use `ParsedExpression::nodes().dump()` to render the canonical expression. You can parse the dump again with the same names and flags when its numeric literals are finite. For aliased variables, allow the runtime names when parsing the dump because those names appear in the rendered expression.
