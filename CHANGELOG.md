# Changelog

All notable changes to this package. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow the package standards'
versioning rules: while the version is `0.x`, a minor release may break, a patch never does.

## [Unreleased]

## [0.4.0] - 2026-12-27

Requires `laravel-rust` 0.7 (was 0.5).

### Changed

- **Breaking:** requires `laravel-rust` 0.7 (was 0.5).

### Migration from 0.3
Update both dependencies if you use the Laravel adapter.
Before:

```toml
[dependencies]
laravel-rust = "0.5"
laravel-rust-expression-language = "0.3"
```

After:

```toml
[dependencies]
laravel-rust = "0.7"
laravel-rust-expression-language = "0.4"
```

If you use only `laravel-rust-expression-language-core`, update it to `"0.4"`. The core crate remains independent of Laravel.

## [0.3.0] - 2026-12-23

Requires `laravel-rust` 0.5 (was 0.4).

### Changed

- **Breaking:** requires `laravel-rust` 0.5 (was 0.4).

### Added

- A Discord community badge, a "Questions and help" contact in the issue chooser and `SUPPORT.md`.

### Fixed

- The install commands and requirement lines in the README and the guides name the current versions.

### Migration from 0.2

Update both dependencies if you use the Laravel adapter.

Before:

```toml
[dependencies]
laravel-rust = "0.4"
laravel-rust-expression-language = "0.2"
```

After:

```toml
[dependencies]
laravel-rust = "0.5"
laravel-rust-expression-language = "0.3"
```

If you use only `laravel-rust-expression-language-core`, update it to `"0.3"`. The core crate remains independent of Laravel.

## [0.2.0] - 2026-12-17

Requires `laravel-rust` 0.4 (was 0.3).

### Changed

- **Breaking:** requires `laravel-rust` 0.4 (was 0.3).

### Migration from 0.1

Update both dependencies if you use the Laravel adapter.

Before:

```toml
[dependencies]
laravel-rust = "0.3"
laravel-rust-expression-language = "0.1"
```

After:

```toml
[dependencies]
laravel-rust = "0.4"
laravel-rust-expression-language = "0.2"
```

If you use only `laravel-rust-expression-language-core`, update it to `"0.2"`. The core crate remains independent of Laravel.

## [0.1.1] - 2026-12-15

### Changed

- Updated `parity.toml`, `README.md`, and `docs/migrating-from-php.md` divergence wording to describe only this package's behavior.

## [0.1.0] - 2026-12-15

Requires `laravel-rust` 0.3 for `laravel-rust-expression-language`; `laravel-rust-expression-language-core` is framework-free.

### Added

- Framework-free `laravel-rust-expression-language-core` crate porting `symfony/expression-language` v8.2.1: lexer, precedence-climbing parser, opaque arena AST with canonical `dump()`, linter (`IGNORE_UNKNOWN_VARIABLES`, `IGNORE_UNKNOWN_FUNCTIONS`), evaluator across all logical, bitwise, arithmetic, comparison, string, strict `in`/`not in`, range (`..`), `matches`, conditional, null-safe (`?.`, `?.()`, `?.[]`), and null-coalescing (`??`) operators.
- Explicit function allowlisting (`min`, `max`, `count` built-ins, `ExpressionFunction`, `ExpressionFunctionProvider`, `ConstantFunctionProvider` for allowlisted constants and unit/backed enums) and caller-exposed object access (`ObjectAccessor`, `SimpleObject`).
- Resource budgets (`Limits`) bounding expression length, tokens, nesting depth, evaluation steps, range length, string size, collection length, variable-name metadata, linear-time regex cost, and 1,024-entry LRU / pluggable `ExpressionCache`.
- Laravel for Rust 0.3 adapter (`laravel-rust-expression-language`) with `ExpressionLanguageConfig` (`EXPRESSION_LANGUAGE_*`), `ExpressionLanguageServiceProvider`, and `ExpressionRule`.
- 252 PHP 8.5 conformance fixtures, 31 security/limit tests, 10 adapter tests, 3 fuzz targets with seed corpora, threat model, and full user documentation.
