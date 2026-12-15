#![no_main]
#![forbid(unsafe_code)]

use laravel_rust_expression_language_core::{
    ExpressionLanguage, Limits, Names, ParseFlags, SimpleObject, Value, Variables,
};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|input: &str| {
    let limits = Limits::default().with_max_cache_entries(0);
    if let Ok(language) = ExpressionLanguage::builder().limits(limits).build() {
        let variables = Variables::from([
            (
                "obj".into(),
                SimpleObject::new("fixture").property("field", 5).build(),
            ),
            ("nullish".into(), Value::Null),
            ("text".into(), Value::from("Example")),
            ("items".into(), Value::List(vec![Value::Int(1), Value::Null])),
        ]);
        let names = variables.keys().cloned().collect::<Names>();
        if let Ok(parsed) = language.parse(input, &names, ParseFlags::IGNORE_UNKNOWN_VARIABLES) {
            let _ = language.evaluate(&parsed, &variables);
        }
    }
});
