# Threat Model: `laravel-rust-expression-language`

## Scope and trust boundary

Applications often evaluate expressions supplied by configuration files, rule builders, workflow
definitions, or semi-trusted/untrusted end users.

- **Untrusted inputs:** expression source strings, dynamic regex patterns passed to `matches`,
  variable names and aliases, and runtime variable values supplied to `evaluate()`.
- **Trusted inputs:** the application's registered [`ExpressionFunction`] callbacks,
  [`ObjectAccessor`] implementations, [`ConstantFunctionProvider`] allowlists, and [`Limits`]
  configuration.

## Security guarantees

1. **No arbitrary code execution or reflection**
   - Expressions are parsed into an explicit AST and interpreted directly; there is no `eval`, no
     dynamic code generation (`compile()`), and no PHP `unserialize()`.
   - Only functions explicitly registered on `ExpressionLanguage` may be called. Default built-ins
     are limited to `min`, `max`, and `count`.
   - `constant()` and `enum()` are **not** registered by default. Callers must opt in by registering
     a `ConstantFunctionProvider` backed by an explicit map of named values and allowlist patterns.
     `self::`, `static::`, and `parent::` are always denied regardless of wildcard patterns.
   - Property reads (`a.b`) and method calls (`a.b()`) operate exclusively through the caller's
     explicit `ObjectAccessor` implementation. The evaluator validates borrowed properties and
     constant registry entries before cloning them. `SimpleObject` and the constant registry drop
     stored lists and maps iteratively. Custom accessors can opt into checked-before-clone reads
     with `get_property_ref()`.
   - `ExpressionRule` rejects validation if resolving a registered `ExpressionLanguage` fails.
     It uses the default language when no service is registered or no application context is active.

2. **Bounded CPU and memory (DoS resistance)**
   - **Input size:** `Limits::max_expression_len` (default 64 KiB) and `Limits::max_tokens` (default
     4,096) reject oversized expressions before parsing.
   - **Nesting and stack safety:** `Limits::max_nesting_depth` (default 256, matching Symfony) bounds
     both parser recursion and linear AST chain depth (`1+1+...`, `a.b.c...`). AST deallocation
     handles deep trees iteratively to prevent stack overflow on `Drop`.
   - **Evaluation step budget:** `Limits::max_eval_steps` (default 10,000) bounds total AST node
     evaluations and inner collection/range iterations per `evaluate()` call. Equality, ordering,
     membership and `min()`/`max()` use iterative comparison. Comparing values and entries,
     building and consulting key indexes, and parsing numeric strings consume the same budget.
   - **Allocation bounds:**
     - `Limits::max_range_len` (default 10,000) prevents memory exhaustion via `1..1000000000`.
     - `Limits::max_string_len` (default 1 MiB) prevents quadratic/exponential string concatenation
       bombs (`s ~ s ~ s ...`).
     - `Limits::max_collection_len` (default 10,000) bounds array and hash literal sizes.
   - **Name metadata and cache bounds:** source length is checked before inspecting variable names.
     With `E = max_expression_len` and `C = max_collection_len`, at most `C` name entries and `E`
     aggregate UTF-8 bytes of name text are accepted. Each alias contributes both its runtime
     and source name bytes. The local LRU retains at most `max_cache_entries` entries (default
     1,024). Each encoded cache key is at most `3 × (2E + 2C + 5)` bytes, allowing `E` each
     for source and name text, up to `2C` separators, up to five source/flag delimiter and flag
     bytes, and percent encoding. The cache identity retains at most `E` bytes of variable-name
     text and `C` name entries. It shares the registered function names for the language.

3. **ReDoS resistance (`matches` operator)**
   - Regular expressions execute on Rust's linear-time `regex` crate (finite automaton engine),
     which guarantees linear matching time in the subject length and rejects backtracking constructs
     such as backreferences and lookaround.
   - Pattern length (`max_regex_pattern_len`, default 4 KiB), compiled NFA size
     (`max_regex_size_bytes`, default 256 KiB), DFA cache size (`max_regex_dfa_size_bytes`, default
     512 KiB), and subject length (`max_regex_subject_bytes`, default 64 KiB) are bounded.

4. **Memory safety**
   - Every first-party library crate sets `#![forbid(unsafe_code)]`, denies `clippy::unwrap_used`
     and `clippy::expect_used`, and avoids panics on malformed input.
   - Fuzz targets exercise the lexer, parser/linter, and evaluator on arbitrary untrusted inputs.

## Application responsibilities

- Keep custom functions and `ObjectAccessor` methods side-effect-free or explicitly authorized, and
  enforce any domain-specific authorization checks before exposing objects to expressions.
- Tighten `Limits` further when evaluating high-throughput untrusted expressions on public endpoints.
- Do not expose sensitive secrets in variable maps or `ConstantFunctionProvider` registries.
- Never share a mutable external `ExpressionCache` across tenants if cached ASTs could leak
  tenant-specific variable-name validation decisions without keying by tenant.
