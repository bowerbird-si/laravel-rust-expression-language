//! Resource and capability boundary tests.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use laravel_rust_expression_language_core::{
    ConstantFunctionProvider, Error, ExpressionCache, ExpressionLanguage, Lexer, LimitKind, Limits,
    LruExpressionCache, Names, ParseFlags, Parser, SimpleObject, Value, Variables,
};

fn language(limits: Limits) -> ExpressionLanguage {
    ExpressionLanguage::builder()
        .limits(limits)
        .build()
        .unwrap_or_else(|error| panic!("{error}"))
}

fn limited<T: std::fmt::Debug>(result: Result<T, Error>, kind: LimitKind) {
    assert!(
        matches!(result, Err(Error::LimitExceeded { limit, .. }) if limit == kind),
        "{result:?}"
    );
}

#[test]
fn expression_length_counts_bytes() {
    let lexer = Lexer::new(Limits::default().with_max_expression_len(4));
    assert!(lexer.tokenize("'é'").is_ok());
    limited(lexer.tokenize("'éé'"), LimitKind::ExpressionLength);
}

#[test]
fn token_budget_ignores_comments_and_end_marker() {
    let lexer = Lexer::new(Limits::default().with_max_tokens(3));
    assert!(lexer.tokenize("1 /* skipped */ + 2").is_ok());
    limited(lexer.tokenize("1 + 2 + 3"), LimitKind::Tokens);
}

#[test]
fn nesting_limit_covers_recursion_and_linear_chains() {
    let el = language(Limits::default().with_max_nesting_depth(8));
    let names = ["a"].into_iter().collect();
    for expression in [
        "(((((((((1)))))))))",
        "1+1+1+1+1+1+1+1+1+1",
        "a.a.a.a.a.a.a.a.a.a",
        "1+(2+(3+(4+(5+6))))",
    ] {
        let Err(Error::Syntax { message, .. }) = el.lint(expression, &names, ParseFlags::NONE) else {
            panic!("expected a nesting diagnostic for {expression}");
        };
        assert!(
            message.contains("Expression is nested too deeply, the maximum nesting level is 8"),
            "{message}"
        );
    }
    assert!(Limits::default().with_max_nesting_depth(0).validate().is_err());
}

#[test]
fn deep_nodes_dump_evaluate_and_drop_on_a_small_stack() {
    std::thread::Builder::new()
        .stack_size(128 * 1024)
        .spawn(|| {
            let limits = Limits::default()
                .with_max_nesting_depth(6000)
                .with_max_tokens(12_000)
                .with_max_eval_steps(12_000);
            let el = language(limits);
            let input = "1+".repeat(5000) + "1";
            let parsed = el.parse(&input, &Names::new(), ParseFlags::NONE).unwrap();
            assert_eq!(parsed.dump().matches(" + ").count(), 5000);
            assert_eq!(el.evaluate(&parsed, &Variables::new()).unwrap(), Value::Int(5001));
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn evaluation_steps_count_nodes_and_inner_iterations() {
    let el = language(Limits::default().with_max_eval_steps(3));
    assert_eq!(el.evaluate("1 + 2", &Variables::new()).unwrap(), Value::Int(3));
    limited(el.evaluate("1 + 2 * 3", &Variables::new()), LimitKind::EvalSteps);
    limited(el.evaluate("1..4", &Variables::new()), LimitKind::EvalSteps);
}

#[test]
fn range_budget_rejects_billion_element_ranges() {
    let el = ExpressionLanguage::new();
    limited(
        el.evaluate("1..1000000000", &Variables::new()),
        LimitKind::RangeLength,
    );
    let extreme = Variables::from([
        ("lo".into(), Value::Int(i64::MIN)),
        ("hi".into(), Value::Int(i64::MAX)),
    ]);
    limited(el.evaluate("lo..hi", &extreme), LimitKind::RangeLength);
}

#[test]
fn string_budget_caps_concatenation() {
    let el = language(Limits::default().with_max_string_len(64));
    let values = Variables::from([("s".into(), Value::from("a".repeat(32)))]);
    assert!(el.evaluate("s ~ s", &values).is_ok());
    limited(el.evaluate("s ~ s ~ s", &values), LimitKind::StringLength);
}

#[test]
fn collection_budget_covers_literals_runtime_values_and_ranges() {
    let el = language(Limits::default().with_max_collection_len(2));
    assert!(el.evaluate("[1, 2]", &Variables::new()).is_ok());
    for input in ["[1, 2, 3]", "{a: 1, b: 2, c: 3}", "1..3"] {
        limited(el.evaluate(input, &Variables::new()), LimitKind::CollectionLength);
    }
    let variables = Variables::from([("v".into(), Value::List(vec![Value::Null; 3]))]);
    limited(el.evaluate("v", &variables), LimitKind::CollectionLength);
}

#[test]
fn regex_pattern_budget_rejects_before_compiling() {
    let el = language(Limits::default().with_max_regex_pattern_len(4));
    let values = Variables::from([("p".into(), Value::from("/abc/"))]);
    limited(
        el.evaluate("'abc' matches p", &values),
        LimitKind::RegexPatternLength,
    );
}

#[test]
fn regex_compilation_budget_limits_expanded_patterns() {
    let el = language(Limits::default().with_max_regex_size_bytes(1024));
    limited(
        el.evaluate("'x' matches '/a{10000}/'", &Variables::new()),
        LimitKind::RegexSize,
    );
}

#[test]
fn regex_dfa_budget_allows_bounded_fallback() {
    let el = language(Limits::default().with_max_regex_dfa_size_bytes(0));
    assert_eq!(
        el.evaluate("'aaaaab' matches '/^(a|aa)+b$/'", &Variables::new())
            .unwrap(),
        Value::Int(1)
    );
}

#[test]
fn regex_subject_budget_handles_dynamic_strings() {
    let el = language(Limits::default().with_max_regex_subject_bytes(3));
    let values = Variables::from([("s".into(), Value::from("abcd"))]);
    limited(
        el.evaluate("s matches '/a/'", &values),
        LimitKind::RegexSubjectLength,
    );
}

#[test]
fn regex_engine_rejects_backtracking_features_and_handles_nested_repetition() {
    let el = ExpressionLanguage::new();
    for pattern in [r"/(a+)\1/", "/a(?=b)/"] {
        let values = Variables::from([("p".into(), Value::from(pattern))]);
        assert!(matches!(
            el.evaluate("'aaaa' matches p", &values),
            Err(Error::Syntax { .. })
        ));
    }
    let values = Variables::from([("s".into(), Value::from("a".repeat(65_536)))]);
    assert_eq!(
        el.evaluate("s matches '/^(a+)+b$/'", &values).unwrap(),
        Value::Int(0)
    );
}

#[test]
fn unregistered_functions_fail_even_with_preparsed_ast() {
    let el = ExpressionLanguage::new();
    for input in [
        "file_get_contents('secret')",
        "constant('PHP_VERSION')",
        "enum('Thing::Case')",
    ] {
        assert!(matches!(
            el.evaluate(input, &Variables::new()),
            Err(Error::Syntax { .. })
        ));
    }
    let parsed = Parser::default()
        .parse("unknown()", &Names::new(), ParseFlags::IGNORE_UNKNOWN_FUNCTIONS)
        .unwrap();
    assert!(matches!(
        el.evaluate(&parsed, &Variables::new()),
        Err(Error::Runtime { .. })
    ));
}

#[test]
fn objects_only_expose_registered_members() {
    let invoked = Arc::new(AtomicUsize::new(0));
    let observer = invoked.clone();
    let object = SimpleObject::new("Example")
        .property("visible", Value::Int(7))
        .method("observe", move |_| {
            observer.fetch_add(1, Ordering::Relaxed);
            Ok(Value::Null)
        })
        .build();
    let values = Variables::from([("obj".into(), object)]);
    let el = ExpressionLanguage::new();
    assert_eq!(el.evaluate("obj.visible", &values).unwrap(), Value::Int(7));
    assert_eq!(el.evaluate("obj.missing", &values).unwrap(), Value::Null);
    assert_eq!(el.evaluate("[1][2]", &values).unwrap(), Value::Null);
    assert_eq!(el.evaluate("{a: 1}['b']", &values).unwrap(), Value::Null);
    assert_eq!(el.evaluate("obj.methods ?? 4", &values).unwrap(), Value::Int(4));
    assert!(matches!(
        el.evaluate("obj.missing(obj.observe())", &values),
        Err(Error::Runtime { .. })
    ));
    assert_eq!(invoked.load(Ordering::Relaxed), 0);
}

#[test]
fn constant_provider_does_not_resolve_scope_names_or_outside_registry() {
    let registry = BTreeMap::from_iter([
        ("Roles::PUBLIC".into(), Value::from("ok")),
        ("Roles::PRIVATE".into(), Value::from("secret")),
    ]);
    let provider = ConstantFunctionProvider::new(["*::PUBLIC"], registry.clone()).unwrap();
    assert!(matches!(
        ConstantFunctionProvider::new(["Roles"], registry),
        Err(Error::InvalidArgument { .. })
    ));
    let el = ExpressionLanguage::builder().provider(&provider).build().unwrap();
    for name in ["Roles::PUBLIC", "\\Roles::PUBLIC"] {
        let values = Variables::from([("name".into(), Value::from(name))]);
        assert_eq!(el.evaluate("constant(name)", &values).unwrap(), Value::from("ok"));
    }
    for name in [
        "Roles::PRIVATE",
        "Roles::PUBLIC\n",
        "Roles::PUBLIC\\",
        "\\\\Roles::PUBLIC",
        "SELF::PUBLIC",
        "StaTiC::PUBLIC",
        "\\Parent::PUBLIC",
        "Unset::PUBLIC",
    ] {
        let values = Variables::from([("name".into(), Value::from(name))]);
        assert!(
            matches!(el.evaluate("constant(name)", &values), Err(Error::Runtime { .. })),
            "{name:?}"
        );
    }
}

#[test]
fn cache_budget_and_colliding_symfony_keys_do_not_bypass_validation() {
    let external = Arc::new(LruExpressionCache::new(2));
    let el = ExpressionLanguage::builder()
        .limits(Limits::default().with_max_cache_entries(1))
        .cache(external.clone())
        .build()
        .unwrap();
    let names = ["foo", "x"].into_iter().collect();
    el.parse("foo", &names, ParseFlags::NONE).unwrap();
    let other_names = ["foo|x"].into_iter().collect();
    assert!(matches!(
        el.parse("foo", &other_names, ParseFlags::NONE),
        Err(Error::Syntax { .. })
    ));
    for source in ["1", "2"] {
        el.parse(source, &Names::new(), ParseFlags::NONE).unwrap();
    }
    assert_eq!(external.len(), 2);
    assert!(external.get("foo%2F%2Ffoo%7Cx").is_none());
}

#[test]
fn parsed_expressions_are_safe_to_reuse_concurrently() {
    let el = Arc::new(ExpressionLanguage::new());
    let names = ["obj"].into_iter().collect();
    let parsed = Arc::new(el.parse("obj?.get().value", &names, ParseFlags::NONE).unwrap());
    std::thread::scope(|scope| {
        for i in 0..12_i64 {
            let el = el.clone();
            let parsed = parsed.clone();
            let value = if i % 2 == 0 {
                Value::Null
            } else {
                SimpleObject::new("Outer")
                    .method("get", move |_| {
                        Ok(SimpleObject::new("Inner").property("value", i).build())
                    })
                    .build()
            };
            scope.spawn(move || {
                let values = Variables::from([("obj".into(), value)]);
                for _ in 0..50 {
                    let actual = el.evaluate(parsed.as_ref(), &values).unwrap();
                    assert_eq!(actual, if i % 2 == 0 { Value::Null } else { Value::Int(i) });
                }
            });
        }
    });
}

#[test]
fn arithmetic_handles_signed_boundaries() {
    let values = Variables::from([
        ("min".into(), Value::Int(i64::MIN)),
        ("max".into(), Value::Int(i64::MAX)),
    ]);
    let el = ExpressionLanguage::new();
    assert_eq!(
        el.evaluate("min / -1", &values).unwrap(),
        Value::Float(-(i64::MIN as f64))
    );
    assert_eq!(el.evaluate("min % -1", &values).unwrap(), Value::Int(0));
    assert_eq!(
        el.evaluate("max + 1", &values).unwrap(),
        Value::Float(i64::MAX as f64)
    );
    assert_eq!(el.evaluate("-1 >> 64", &values).unwrap(), Value::Int(-1));
    assert_eq!(el.evaluate("1 << 64", &values).unwrap(), Value::Int(0));
    assert!(matches!(
        el.evaluate("1 << -1", &values),
        Err(Error::Runtime { .. })
    ));
}

#[test]
fn evaluation_budget_caps_repeated_copies_of_large_strings() {
    let el = language(Limits::default().with_max_eval_steps(100));
    let variables = Variables::from([("s".into(), Value::from("a".repeat(256 * 1024)))]);
    limited(el.evaluate("[s, s, s]", &variables), LimitKind::EvalSteps);
}

#[test]
fn nullsafe_marker_stays_in_its_own_access_chain() {
    let el = ExpressionLanguage::new();
    let variables = Variables::from([("nil".into(), Value::Null)]);
    for source in ["(true ? nil?.x : 0).y", "(null ?? nil?.x).y"] {
        assert!(
            matches!(el.evaluate(source, &variables), Err(Error::Runtime { .. })),
            "{source}"
        );
    }
}

#[test]
fn stored_values_are_checked_before_clone_and_drop_on_a_small_stack() {
    fn deep() -> Value {
        (0..20_000).fold(Value::Null, |value, depth| {
            if depth % 2 == 0 {
                Value::List(vec![value])
            } else {
                Value::Map(vec![(0.into(), value)])
            }
        })
    }

    let provider = ConstantFunctionProvider::new(
        ["DEEP", "OK"],
        BTreeMap::from([("DEEP".into(), deep()), ("OK".into(), Value::Int(1))]),
    )
    .unwrap();
    std::thread::Builder::new()
        .stack_size(128 * 1024)
        .spawn(move || {
            let limits = Limits::default().with_max_nesting_depth(8);
            let el = ExpressionLanguage::builder()
                .limits(limits)
                .provider(&provider)
                .build()
                .unwrap();
            let variables = Variables::from([(
                "obj".into(),
                SimpleObject::new("Example")
                    .property("deep", deep())
                    .property("replaced", deep())
                    .property("replaced", 1)
                    .build(),
            )]);
            for expression in ["obj.deep", "obj.deep ?? 1", "constant('DEEP')"] {
                limited(el.evaluate(expression, &variables), LimitKind::NestingDepth);
            }
            for expression in ["obj.replaced", "constant('OK')"] {
                assert_eq!(el.evaluate(expression, &variables).unwrap(), Value::Int(1));
            }
            assert!(matches!(
                ConstantFunctionProvider::new(["*"], BTreeMap::from([("bad\nkey".into(), deep())])),
                Err(Error::InvalidArgument { .. })
            ));
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn variable_name_metadata_is_bounded_before_cache_access() {
    let cache = Arc::new(LruExpressionCache::new(4));
    let el = ExpressionLanguage::builder()
        .limits(
            Limits::default()
                .with_max_expression_len(8)
                .with_max_collection_len(2),
        )
        .cache(cache.clone())
        .build()
        .unwrap();
    let many = ["x", "y", "z"];
    let variables = many.into_iter().map(|name| (name.into(), Value::Null)).collect();
    limited(el.evaluate("1", &variables), LimitKind::CollectionLength);
    limited(el.evaluate("123456789", &variables), LimitKind::ExpressionLength);
    let variables = Variables::from([("é".repeat(4096), Value::Null)]);
    limited(el.evaluate("1", &variables), LimitKind::ExpressionLength);
    let names = many.into_iter().collect();
    limited(
        el.parse("1", &names, ParseFlags::NONE),
        LimitKind::CollectionLength,
    );
    limited(
        el.lint("1", &names, ParseFlags::NONE),
        LimitKind::CollectionLength,
    );

    let mut names = Names::new();
    names.alias("ééé", "abc");
    limited(
        el.parse("1", &names, ParseFlags::NONE),
        LimitKind::ExpressionLength,
    );
    limited(
        el.lint("1", &names, ParseFlags::NONE),
        LimitKind::ExpressionLength,
    );
    assert!(cache.is_empty());
    assert_eq!(el.evaluate("1", &Variables::new()).unwrap(), Value::Int(1));
    assert_eq!(cache.len(), 1);
}

#[test]
fn cache_orders_integer_and_float_names_exactly_at_the_precision_boundary() {
    let cache = Arc::new(LruExpressionCache::new(4));
    let el = ExpressionLanguage::builder()
        .limits(Limits::default().with_max_cache_entries(0))
        .cache(cache.clone())
        .build()
        .unwrap();
    let names = [
        "9007199254740993",
        "9007199254740994.0",
        "9007199254740992.0",
        "9007199254740992",
        "-9007199254740993",
        "-9007199254740992.0",
        "-9007199254740992",
    ];
    let sorted_key = concat!(
        "1%2F%2F-9007199254740993%7C-9007199254740992%7C-9007199254740992.0",
        "%7C9007199254740992%7C9007199254740992.0%7C9007199254740993%7C9007199254740994.0",
    );
    for entries in [names.into_iter().collect(), names.into_iter().rev().collect()] {
        el.parse("1", &entries, ParseFlags::NONE).unwrap();
    }
    assert!(cache.get(sorted_key).is_some());
    assert_eq!(cache.len(), 1);
}

#[test]
fn comparisons_charge_steps_after_operand_validation() {
    let array = Value::List(vec![Value::Int(1); 8]);
    let variables = Variables::from([
        ("a".into(), array.clone()),
        ("b".into(), array.clone()),
        ("haystack".into(), Value::List(vec![array])),
    ]);
    let el = language(Limits::default().with_max_eval_steps(20));
    for control in ["a and b", "a and haystack"] {
        assert_eq!(el.evaluate(control, &variables).unwrap(), Value::Bool(true));
    }
    for expression in [
        "a == b",
        "a != b",
        "a === b",
        "a !== b",
        "a < b",
        "a <= b",
        "a > b",
        "a >= b",
        "a in haystack",
        "a not in haystack",
        "min(a, b)",
        "max(a, b)",
    ] {
        limited(el.evaluate(expression, &variables), LimitKind::EvalSteps);
    }
    let el = language(Limits::default().with_max_eval_steps(3));
    let strings = Variables::from([("a".into(), Value::from("12")), ("b".into(), Value::from("12.0"))]);
    limited(el.evaluate("a == b", &strings), LimitKind::EvalSteps);
    let el = language(Limits::default().with_max_eval_steps(4));
    limited(el.evaluate("a == b", &strings), LimitKind::EvalSteps);
}

#[test]
fn bitwise_strings_limit_utf8_expansion() {
    let variables = Variables::from([
        ("a".into(), Value::from("AAA")),
        ("b".into(), Value::from("é")),
        ("c".into(), Value::from("ê")),
        ("d".into(), Value::from("Aé")),
    ]);
    let el = language(Limits::default().with_max_string_len(3));
    for expression in ["~a", "a | b", "a ^ b", "b & d"] {
        limited(el.evaluate(expression, &variables), LimitKind::StringLength);
    }
    let el = language(Limits::default().with_max_string_len(9));
    assert_eq!(el.evaluate("~a", &variables).unwrap(), Value::from("���"));
    assert_eq!(el.evaluate("b & c", &variables).unwrap(), Value::from("è"));
}

#[test]
fn constant_provider_rejects_malformed_names_at_construction_and_lookup() {
    let provider = ConstantFunctionProvider::new(["*", "*::*"], BTreeMap::new()).unwrap();
    let el = ExpressionLanguage::builder().provider(&provider).build().unwrap();
    for name in [
        "",
        "Thing::CA\tSE",
        "Thing::CA\nSE",
        "Thing::CA\rSE",
        "Thing::CA\0SE",
        "Thing::CA\x7fSE",
        r"Foo\\Bar::Case",
        r"\::Case",
        r"Foo\::Case",
        r"\\Foo::Case",
        "::Case",
        "Foo::",
        "Foo::Bar::Case",
        "SELF::PUBLIC",
        "StaTiC::PUBLIC",
        r"\Parent::PUBLIC",
    ] {
        assert!(
            matches!(
                ConstantFunctionProvider::new([name], BTreeMap::new()),
                Err(Error::InvalidArgument { .. })
            ),
            "{name:?}"
        );
        assert!(
            matches!(
                ConstantFunctionProvider::new(["*::*"], BTreeMap::from([(name.into(), Value::Null)])),
                Err(Error::InvalidArgument { .. })
            ),
            "{name:?}"
        );
        let variables = Variables::from([("name".into(), Value::from(name))]);
        for (function, kind) in [("constant(name)", "Constant"), ("enum(name)", "Enum case")] {
            assert!(
                matches!(
                    el.evaluate(function, &variables),
                    Err(Error::Runtime { message }) if message == format!("{kind} \"{name}\" is not allowed.")
                ),
                "{name:?}"
            );
        }
    }
}

#[test]
fn regex_anchors_follow_supported_pcre_semantics() {
    let el = ExpressionLanguage::new();
    let run = |subject, pattern| {
        let variables = Variables::from([
            ("subject".into(), Value::from(subject)),
            ("pattern".into(), Value::from(pattern)),
        ]);
        el.evaluate("subject matches pattern", &variables)
    };
    for (subject, pattern, expected) in [
        ("foo\n", "/^foo$/", 1),
        ("foo\n", "/^foo$/D", 0),
        ("x\nfoo\nz", "/^foo$/m", 1),
        ("$", "/[[:alpha:]$]/", 1),
        ("$", "/[]$]/", 1),
        ("x", "/[^]$]/", 1),
        ("$", r"/\$/", 1),
        ("foobar", "/foo/A", 1),
        ("xfoo", "/foo/A", 0),
        ("xbar", "/foo|bar/A", 0),
        ("foo\n", "/foo$ # trailing comment/xA", 1),
        ("b\n", "/(?:a$ | b$ )/x", 1),
    ] {
        assert_eq!(run(subject, pattern).unwrap(), Value::Int(expected), "{pattern}");
    }
    for (pattern, reason) in [
        (r"/a$\n/", "non-terminal"),
        (r"/(a$)\n/", "non-terminal"),
        (r"/(a$|b)\n/", "non-terminal"),
        ("/a$ # comment\n b/x", "non-terminal"),
        ("/(?m)^foo$/", "scoped"),
        ("/(?x:foo$)/", "scoped"),
    ] {
        assert!(
            matches!(
                run("foo\n", pattern),
                Err(Error::Syntax { message, .. }) if message.contains(reason)
            ),
            "{pattern}"
        );
    }
}

#[test]
fn extremum_charges_for_selected_large_string_copy() {
    let text = Value::from("x".repeat(16 * 1024));
    let variables = Variables::from([("text".into(), text)]);
    let el = language(Limits::default().with_max_eval_steps(9));
    limited(el.evaluate("min(text, true)", &variables), LimitKind::EvalSteps);
    limited(el.evaluate("max(text, false)", &variables), LimitKind::EvalSteps);
}

#[test]
fn dump_preserves_explicit_inner_null_coalesce() {
    let el = ExpressionLanguage::new();
    let empty = Names::new();
    let plain = el.parse("missing ?? 3", &empty, ParseFlags::NONE).unwrap();
    let explicit = el
        .parse("(missing ?? null) ?? 3", &empty, ParseFlags::NONE)
        .unwrap();
    assert_eq!(plain.dump(), "((missing ?? null) ?? (3))");
    assert_eq!(explicit.dump(), "((((missing ?? null) ?? (null))) ?? (3))");
}

#[test]
fn aliased_names_parse_and_evaluate_repeated_references() {
    let el = ExpressionLanguage::new();
    let mut names = Names::new();
    let alias = "runtime_alias_".repeat(40);
    names.alias(alias.clone(), "x");
    let source = vec!["x"; 64].join(" + ");
    let parsed = el.parse(&source, &names, ParseFlags::NONE).unwrap();
    let variables = Variables::from([(alias, Value::Int(1))]);
    assert_eq!(el.evaluate(&parsed, &variables).unwrap(), Value::Int(64));
}
