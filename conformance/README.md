# Conformance

PHP is the oracle. The pinned PHP project in `php/` runs every case in `cases/` through
`symfony/expression-language` v8.2.1 and writes self-contained results (both inputs and PHP outputs)
to `fixtures/`. Both the Rust tests and the follower Go port compare their output against the
committed files in `fixtures/`.

```text
conformance/
├── cases/       inputs, one case per call or scenario, each with a stable id
├── php/         the Composer project that pins symfony/expression-language v8.2.1
├── fixtures/    PHP's output, generated and committed, with manifest.json provenance
└── generate.sh  the regeneration command named in parity.toml
```

## Fixture count rule

`[fixtures] count` in `parity.toml` equals `total_cases` in `conformance/fixtures/manifest.json`:
the sum of entries in the `cases` array across all group JSON files in `conformance/fixtures/`
(excluding `manifest.json`).

## Value encoding

Inputs and outputs use tagged JSON objects so integer, float, boolean, string, null, list, ordered
map, object, and enum values round-trip without ambiguity across Rust and Go:

- `{"t": "null"}`
- `{"t": "bool", "v": true}`
- `{"t": "int", "v": 42}`
- `{"t": "float", "v": 1.5}` (or `"INF"`, `"-INF"`, `"NAN"`)
- `{"t": "string", "v": "abc"}`
- `{"t": "list", "v": [...]}`
- `{"t": "map", "v": [[key, value], ...]}`
- `{"t": "enum", "class": "...", "name": "...", "value": ...}`

## Regenerate and check

Regenerate in the pinned image (`[environment] image` in `parity.toml`), then compare:

```sh
scripts/kit parity regenerate
scripts/kit parity check     # fails if the committed fixtures differ from what PHP generates
```

Never edit a fixture by hand. The `php-parity` skill describes cases, diffs and differences from PHP.
