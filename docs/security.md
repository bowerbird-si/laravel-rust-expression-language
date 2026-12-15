# Security and limits

Trust boundaries, default resource budgets, linear-time regex enforcement, and application responsibilities when evaluating untrusted expressions.

## Trust boundary

Treat expression source strings, dynamic regex patterns passed to `matches`, and runtime variable values as untrusted input whenever they originate from users, webhooks, or editable configuration.

- **No dynamic code generation or deserialization:** expressions are parsed into an AST and evaluated directly. There is no `compile()` code emitter and no PHP `unserialize()`.
- **Allowlisted functions only:** default built-ins are `min()`, `max()`, and `count()`. Every other function must be registered explicitly.
- **No default `constant()` or `enum()`:** callers opt in with `ConstantFunctionProvider` and an explicit value map plus allowlist patterns. `self::`, `static::`, and `parent::` are always denied.
- **Explicit object access only:** `Value::Object` accesses only properties and methods exposed through your `ObjectAccessor` or `SimpleObject`.
- **Zero `unsafe` code:** both first-party crates set `#![forbid(unsafe_code)]`, and fuzz targets exercise the lexer, parser, and evaluator.

See the [threat model](../design/threat-model.md) for the full analysis and [SECURITY.md](../SECURITY.md) for private vulnerability reporting.

## Default resource limits

Every `ExpressionLanguage` enforces `Limits`. In Laravel for Rust, `ExpressionLanguageConfig` reads overrides from `EXPRESSION_LANGUAGE_*` environment variables:

| Limit field | Environment variable | Default | Protects against |
| --- | --- | --- | --- |
| `max_expression_len` | `EXPRESSION_LANGUAGE_MAX_EXPRESSION_LEN` | `65_536` | Oversized expression payloads |
| `max_tokens` | `EXPRESSION_LANGUAGE_MAX_TOKENS` | `4_096` | Token floods before parsing |
| `max_nesting_depth` | `EXPRESSION_LANGUAGE_MAX_NESTING_DEPTH` | `256` | Stack overflow from deep recursion or linear chains |
| `max_eval_steps` | `EXPRESSION_LANGUAGE_MAX_EVAL_STEPS` | `10_000` | CPU exhaustion during evaluation and collection scans |
| `max_range_len` | `EXPRESSION_LANGUAGE_MAX_RANGE_LEN` | `10_000` | Memory exhaustion via `1..1000000000` |
| `max_string_len` | `EXPRESSION_LANGUAGE_MAX_STRING_LEN` | `1_048_576` | Exponential string concatenation (`s ~ s ~ s`) |
| `max_collection_len` | `EXPRESSION_LANGUAGE_MAX_COLLECTION_LEN` | `10_000` | Oversized array/hash literals and runtime copies |
| `max_regex_pattern_len` | `EXPRESSION_LANGUAGE_MAX_REGEX_PATTERN_LEN` | `4_096` | Oversized regex patterns |
| `max_regex_size_bytes` | `EXPRESSION_LANGUAGE_MAX_REGEX_SIZE_BYTES` | `262_144` | Compiled NFA memory blowup |
| `max_regex_dfa_size_bytes` | `EXPRESSION_LANGUAGE_MAX_REGEX_DFA_SIZE_BYTES` | `524_288` | DFA cache memory growth |
| `max_regex_subject_bytes` | `EXPRESSION_LANGUAGE_MAX_REGEX_SUBJECT_BYTES` | `65_536` | Scanning very large subjects |
| `max_cache_entries` | `EXPRESSION_LANGUAGE_MAX_CACHE_ENTRIES` | `1_024` | Unbounded parsed-expression cache growth |

- `max_nesting_depth = 0` returns `Error::InvalidArgument` and fails application `boot()` in Laravel.
- `max_cache_entries = 0` disables the local LRU. A configured external `ExpressionCache` still works.
- `max_regex_dfa_size_bytes = 0` disables the lazy DFA cache; matching still runs within the compiled regex size limit.
- A zero value for any other limit prohibits non-empty work or allocations of that kind.

Variable metadata is checked before name cloning, sorting, or cache access. The count of name entries is bounded by `max_collection_len`. Their aggregate UTF-8 bytes, including both strings in an alias entry, are bounded by `max_expression_len`. The source has a separate `max_expression_len` bound. With `E = max_expression_len` and `C = max_collection_len`, each local entry retains at most `3 × (2E + 2C + 5)` bytes of percent-encoded key and `E` bytes of variable-name identity text, plus the parsed expression and collection overhead. Registered function names in the identity are shared within the language instance.

## ReDoS protection

The `matches` operator uses Rust's finite-automaton `regex` crate, which guarantees linear-time matching in the subject length and rejects backtracking features (lookaround, backreferences). Combined with the four `max_regex_*` limits, untrusted patterns and subjects cannot trigger catastrophic backtracking.

## What your application must still do

- Keep custom function callbacks and `ObjectAccessor` methods side-effect-free or explicitly authorized.
- Tighten `Limits` (such as lower `max_eval_steps` and `max_range_len`) on public endpoints with high request rates.
- Do not place secrets or privileged credentials inside `Variables` or `ConstantFunctionProvider` maps.
- Key any shared external `ExpressionCache` by tenant if custom functions or validation rules differ across tenants.
