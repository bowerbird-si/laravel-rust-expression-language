//! Differential tests against the pinned Symfony PHP fixtures.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};

use laravel_rust_expression_language_core::{
    ConstantFunctionProvider, EnumValue, Error, ExpressionCache, ExpressionFunction,
    ExpressionFunctionProvider, ExpressionLanguage, Lexer, LruExpressionCache, MapKey, Names, ParseFlags,
    ParsedExpression, SimpleObject, TokenValue, Value, Variables,
};
use serde::Deserialize;
use serde_json::{Value as Json, json};

#[derive(Deserialize)]
struct Fixtures {
    cases: Vec<Case>,
}

#[derive(Deserialize)]
struct Case {
    id: String,
    #[serde(rename = "in")]
    input: Json,
    #[serde(rename = "out")]
    expected: Json,
}

impl Case {
    fn require<T, E: std::fmt::Debug>(&self, result: Result<T, E>) -> T {
        result.unwrap_or_else(|error| panic!("{}: {error:?}", self.id))
    }

    fn text<'a>(&self, value: &'a Json) -> &'a str {
        value
            .as_str()
            .unwrap_or_else(|| panic!("{}: expected string, got {value}", self.id))
    }

    fn array<'a>(&self, value: &'a Json) -> &'a [Json] {
        value
            .as_array()
            .unwrap_or_else(|| panic!("{}: expected array, got {value}", self.id))
    }

    fn object<'a>(&self, value: &'a Json) -> &'a serde_json::Map<String, Json> {
        value
            .as_object()
            .unwrap_or_else(|| panic!("{}: expected object, got {value}", self.id))
    }

    fn int(&self, value: &Json) -> i64 {
        value
            .as_i64()
            .unwrap_or_else(|| panic!("{}: expected integer, got {value}", self.id))
    }

    fn assert_result<T: std::fmt::Debug>(&self, result: Result<T, Error>) -> Option<T> {
        match result {
            Ok(value) => {
                assert_eq!(
                    self.expected["ok"], true,
                    "{}: unexpected result {value:?}",
                    self.id
                );
                Some(value)
            }
            Err(error) => {
                assert_eq!(self.expected["ok"], false, "{}: {error}", self.id);
                let kind = match error {
                    Error::Syntax { .. } => "SyntaxError",
                    Error::Runtime { .. } => "RuntimeException",
                    Error::DivisionByZero { .. } => "DivisionByZeroError",
                    Error::Logic { .. } => "LogicException",
                    Error::Type { .. } => "TypeError",
                    Error::InvalidArgument { .. } => "InvalidArgumentException",
                    other => panic!("{}: unexpected typed error {other:?}", self.id),
                };
                assert_eq!(json!(kind), self.expected["error_kind"], "{}", self.id);
                assert_eq!(json!(error.to_string()), self.expected["message"], "{}", self.id);
                None
            }
        }
    }

    fn assert_value(&self, result: Result<Value, Error>) {
        if let Some(actual) = self.assert_result(result) {
            let expected = self.value(&self.expected["value"]);
            assert!(
                actual.strict_eq(&expected)
                    || matches!((&actual, &expected), (Value::Float(a), Value::Float(b)) if a.is_nan() && b.is_nan()),
                "{}: {actual:?} != {expected:?}",
                self.id,
            );
        }
    }

    fn value(&self, input: &Json) -> Value {
        let v = &input["v"];
        match self.text(&input["t"]) {
            "null" => Value::Null,
            "bool" => Value::Bool(
                v.as_bool()
                    .unwrap_or_else(|| panic!("{}: invalid bool {v}", self.id)),
            ),
            "int" => Value::Int(self.int(v)),
            "float" => Value::Float(match v.as_str() {
                Some("INF") => f64::INFINITY,
                Some("-INF") => f64::NEG_INFINITY,
                Some("NAN") => f64::NAN,
                _ => v
                    .as_f64()
                    .unwrap_or_else(|| panic!("{}: invalid float {v}", self.id)),
            }),
            "string" => Value::from(self.text(v)),
            "list" => Value::List(self.array(v).iter().map(|value| self.value(value)).collect()),
            "map" => Value::Map(
                self.array(v)
                    .iter()
                    .map(|pair| (self.key(&pair[0]), self.value(&pair[1])))
                    .collect(),
            ),
            "enum" => {
                let class = self.text(&input["class"]);
                let name = self.text(&input["name"]);
                Value::Enum(if input.get("value").is_some() {
                    EnumValue::backed(class, name, self.key(&input["value"]))
                } else {
                    EnumValue::unit(class, name)
                })
            }
            "object" | "std_object" | "strict_object" => self.fixture_object(input),
            other => panic!("{}: unknown fixture value type {other}", self.id),
        }
    }

    fn key(&self, json: &Json) -> MapKey {
        match self.value(json) {
            Value::Int(value) => MapKey::Int(value),
            Value::String(value) => MapKey::String(value),
            value => panic!("{}: invalid key {value:?}", self.id),
        }
    }

    fn fixture_object(&self, input: &Json) -> Value {
        let kind = self.text(&input["t"]);
        let class = match kind {
            "strict_object" => "StrictFixtureObject",
            "std_object" => "stdClass",
            _ => "FixtureObject",
        };
        let mut builder = SimpleObject::new(class);
        if let Some(props) = input["props"].as_object() {
            for (name, value) in props {
                builder = builder.property(name, self.value(value));
            }
        }
        if kind == "strict_object" {
            builder = builder
                .method("bar", |_| Ok(Value::Null))
                .method("add", |args| {
                    Ok(Value::Int(int_arg(args, 0)? + int_arg(args, 1)?))
                })
                .method("not", |_| Ok(Value::Bool(true)))
                .method("echo_arg", |args| {
                    Ok(args.first().cloned().unwrap_or(Value::Null))
                });
        }
        if let Some(methods) = input["methods"].as_object() {
            let counter = Arc::new(AtomicI64::new(0));
            for (name, value) in methods {
                builder = match value.as_str() {
                    Some("__counter__") => {
                        let counter = counter.clone();
                        builder.method(name, move |_| {
                            Ok(Value::Int(counter.fetch_add(1, Ordering::Relaxed) + 1))
                        })
                    }
                    Some("__fail__") => builder.method(name, |_| {
                        Err(Error::Runtime {
                            message: "Short-circuit violated: fail() was called.".into(),
                        })
                    }),
                    _ => {
                        let value = self.value(value);
                        builder.method(name, move |_| Ok(value.clone()))
                    }
                };
            }
        }
        builder.build()
    }

    fn names(&self, input: &Json) -> Names {
        if let Some(aliases) = input.as_object() {
            let mut names = Names::new();
            for (runtime, source) in aliases {
                names.alias(runtime, self.text(source));
            }
            names
        } else {
            input
                .as_array()
                .into_iter()
                .flatten()
                .map(|name| self.text(name))
                .collect()
        }
    }

    fn flags(&self, input: &Json) -> ParseFlags {
        let mut flags = ParseFlags::NONE;
        for flag in input.as_array().into_iter().flatten() {
            flags |= match self.text(flag) {
                "IGNORE_UNKNOWN_VARIABLES" => ParseFlags::IGNORE_UNKNOWN_VARIABLES,
                "IGNORE_UNKNOWN_FUNCTIONS" => ParseFlags::IGNORE_UNKNOWN_FUNCTIONS,
                other => panic!("{}: unknown parse flag {other}", self.id),
            };
        }
        flags
    }

    fn provider(&self) -> Result<ConstantFunctionProvider, Error> {
        let mut constants = BTreeMap::new();
        for (name, value) in [
            ("ROLE_ADMIN", "admin"),
            ("ROLE_USER", "user"),
            ("SECRET", "secret"),
        ] {
            constants.insert(format!("FixtureConstants::{name}"), Value::from(value));
        }
        for case in [
            EnumValue::unit("FixtureUnitEnum", "Alpha"),
            EnumValue::unit("FixtureUnitEnum", "Beta"),
            EnumValue::backed("FixtureBackedEnum", "Active", MapKey::String("active".into())),
            EnumValue::backed("FixtureBackedEnum", "Disabled", MapKey::String("disabled".into())),
        ] {
            constants.insert(ConstantFunctionProvider::enum_name(&case), Value::Enum(case));
        }
        ConstantFunctionProvider::new(
            self.array(&self.input["allowed_constants"])
                .iter()
                .map(|value| self.text(value)),
            constants,
        )
    }

    fn evaluate(&self) -> Result<Value, Error> {
        let source = self.text(&self.input["expression"]);
        let variables: Variables = self.input["values"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(name, value)| (name.clone(), self.value(value)))
            .collect();
        let mut language = ExpressionLanguage::new();
        if self.input["use_custom_provider"] == true {
            language.register_provider(&CustomProvider)?;
        }
        if self.input.get("allowed_constants").is_some() {
            language.register_provider(&self.provider()?)?;
        }
        if self.input["reuse_parsed_with_null_first"] == true {
            let names = variables.keys().cloned().collect();
            let parsed = self.require(language.parse(source, &names, ParseFlags::NONE));
            let null_values = variables.keys().cloned().map(|key| (key, Value::Null)).collect();
            let first = self.require(language.evaluate(&parsed, &null_values));
            assert_eq!(first, Value::Null, "{}: first evaluation", self.id);
            return language.evaluate(&parsed, &variables);
        }
        language.evaluate(source, &variables)
    }
}

fn int_arg(args: &[Value], index: usize) -> Result<i64, Error> {
    match args.get(index) {
        Some(Value::Int(value)) => Ok(*value),
        _ => Err(Error::Type {
            message: format!("Argument {index} must be an integer"),
        }),
    }
}

struct CustomProvider;

impl ExpressionFunctionProvider for CustomProvider {
    fn functions(&self) -> Vec<ExpressionFunction> {
        vec![
            ExpressionFunction::new("identity", |_, args| {
                Ok(args.first().cloned().unwrap_or(Value::Null))
            }),
            ExpressionFunction::new("upper", |_, args| match args.first() {
                Some(Value::String(value)) => Ok(Value::from(value.to_ascii_uppercase())),
                _ => Err(Error::Type {
                    message: "upper expects a string".into(),
                }),
            }),
            ExpressionFunction::new("add_with_ctx", |context, args| {
                let offset = match context.get("offset") {
                    Some(Value::Int(value)) => *value,
                    _ => 0,
                };
                Ok(Value::Int(int_arg(args, 0)? + offset))
            }),
            ExpressionFunction::new("join_args", |_, args| {
                let strings: Result<Vec<_>, _> = args
                    .iter()
                    .map(|value| match value {
                        Value::String(value) => Ok(value.as_str()),
                        _ => Err(Error::Type {
                            message: "join_args expects strings".into(),
                        }),
                    })
                    .collect();
                Ok(Value::from(strings?.join("-")))
            }),
        ]
    }
}

struct TracingCache {
    keys: Mutex<Vec<String>>,
    store: LruExpressionCache,
}

impl TracingCache {
    fn new() -> Self {
        Self {
            keys: Mutex::default(),
            store: LruExpressionCache::new(2048),
        }
    }
}

impl ExpressionCache for TracingCache {
    fn get(&self, key: &str) -> Option<ParsedExpression> {
        self.keys
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(key.into());
        self.store.get(key)
    }

    fn insert(&self, key: &str, expression: ParsedExpression) {
        self.store.insert(key, expression);
    }
}

macro_rules! fixtures {
    ($file:literal) => {{
        let raw = include_str!(concat!("../../../conformance/fixtures/", $file, ".json"));
        serde_json::from_str::<Fixtures>(raw)
            .unwrap_or_else(|error| panic!("{} fixture file: {error}", $file))
            .cases
    }};
}

#[test]
fn lexer_matches_php_fixtures() {
    for case in fixtures!("lexer") {
        let source = case.text(&case.input["expression"]);
        if let Some(stream) = case.assert_result(Lexer::default().tokenize(source)) {
            let tokens = case.array(&case.expected["tokens"]);
            assert_eq!(stream.tokens().len(), tokens.len(), "{}", case.id);
            for (actual, expected) in stream.tokens().iter().zip(tokens) {
                assert_eq!(
                    actual.kind.to_string(),
                    case.text(&expected["type"]),
                    "{}",
                    case.id
                );
                assert_eq!(actual.cursor as i64, case.int(&expected["cursor"]), "{}", case.id);
                let value = match &actual.value {
                    TokenValue::Null => Value::Null,
                    TokenValue::Int(value) => Value::Int(*value),
                    TokenValue::Float(value) => Value::Float(*value),
                    TokenValue::String(value) => Value::String(value.clone()),
                    other => panic!("{}: unexpected token value {other:?}", case.id),
                };
                assert_eq!(value, case.value(&expected["value"]), "{}", case.id);
            }
        }
    }
}

#[test]
fn parser_and_linter_match_php_fixtures() {
    for case in fixtures!("parser") {
        let language = ExpressionLanguage::new();
        let expression = case.text(&case.input["expression"]);
        let names = case.names(&case.input["names"]);
        let flags = case.flags(&case.input["flags"]);
        match case.text(&case.input["fn"]) {
            "parse_dump" => {
                if let Some(parsed) = case.assert_result(language.parse(expression, &names, flags)) {
                    let dump = parsed.dump();
                    assert_eq!(dump, case.text(&case.expected["dump"]), "{}", case.id);
                    if !dump.contains("INF") && case.id != "parse-null-coalesce-unknown-var" {
                        // Symfony dumps aliases using their runtime names. Keep the fixture's
                        // original parse above, and allow those names in the round-trip context.
                        let mut round_trip_names = names.clone();
                        if let Some(aliases) = case.input["names"].as_object() {
                            for runtime_name in aliases.keys() {
                                round_trip_names.allow(runtime_name.as_str());
                            }
                        }
                        let original = case.require(language.parse(expression, &round_trip_names, flags));
                        let reparsed = case.require(language.parse(&dump, &round_trip_names, flags));
                        assert_eq!(original.dump(), dump, "{}: round-trip context", case.id);
                        assert_eq!(reparsed.dump(), dump, "{}: round trip", case.id);
                    }
                }
            }
            "lint" => {
                case.assert_result(language.lint(expression, &names, flags));
            }
            other => panic!("{}: unexpected parser scenario {other}", case.id),
        }
    }
}

#[test]
fn operators_match_php_fixtures() {
    for case in fixtures!("operators") {
        case.assert_value(case.evaluate());
    }
}

#[test]
fn access_and_null_match_php_fixtures() {
    for case in fixtures!("access_and_null") {
        case.assert_value(case.evaluate());
    }
}

#[test]
fn functions_and_cache_match_php_fixtures() {
    for case in fixtures!("functions_and_cache") {
        match case.text(&case.input["fn"]) {
            "evaluate" => case.assert_value(case.evaluate()),
            "constant_provider_init" => {
                case.assert_result(case.provider());
            }
            "register_after_use" => register_after_use(&case),
            "cache_key" => cache_keys(&case),
            "cache_lru" => cache_lru(&case),
            other => panic!("{}: unexpected function/cache scenario {other}", case.id),
        }
    }
}

fn register_after_use(case: &Case) {
    let mut language = ExpressionLanguage::new();
    match case.text(&case.input["after"]) {
        "parse" => {
            case.require(language.parse("1", &Names::new(), ParseFlags::NONE));
        }
        "evaluate" => {
            case.require(language.evaluate("1", &Variables::new()));
        }
        other => panic!("{}: unexpected registration scenario {other}", case.id),
    }
    let result = match case.text(&case.input["method"]) {
        "register" => language.register("custom", |_, _| Ok(Value::Null)),
        "addFunction" => language.add_function(ExpressionFunction::new("custom", |_, _| Ok(Value::Null))),
        "registerProvider" => language.register_provider(&CustomProvider),
        other => panic!("{}: unexpected registration method {other}", case.id),
    };
    case.assert_result(result);
}

fn cache_keys(case: &Case) {
    let cache = Arc::new(TracingCache::new());
    let language = case.require(ExpressionLanguage::builder().cache(cache.clone()).build());
    for call in case.array(&case.input["calls"]) {
        case.require(language.parse(
            case.text(&call["expression"]),
            &case.names(&call["names"]),
            case.flags(&call["flags"]),
        ));
    }
    let calls = case.require(cache.keys.lock());
    assert_eq!(json!(*calls), case.expected["cache_get_keys"], "{}", case.id);
}

fn cache_lru(case: &Case) {
    let cache = Arc::new(TracingCache::new());
    let language = case.require(ExpressionLanguage::builder().cache(cache.clone()).build());
    let parse = |source: &str| case.require(language.parse(source, &Names::new(), ParseFlags::NONE));
    for n in 0..case.int(&case.input["fill_count"]) {
        parse(&n.to_string());
    }
    for touch in case.array(&case.input["touch_before_evict"]) {
        parse(case.text(touch));
    }
    parse(case.text(&case.input["evict_trigger"]));
    let expected = case.object(&case.expected["probe_pool_calls"]);
    for probe in case.array(&case.input["probe"]) {
        let probe = case.text(probe);
        case.require(cache.keys.lock()).clear();
        parse(probe);
        let count = case.require(cache.keys.lock()).len();
        assert_eq!(
            json!(vec!["getItem"; count]),
            expected[probe],
            "{}: {probe}",
            case.id
        );
    }
}
