#![no_main]
#![forbid(unsafe_code)]

use laravel_rust_expression_language_core::{Names, ParseFlags, Parser};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|input: &str| {
    let parser = Parser::default();
    let names = Names::new();
    let flags = ParseFlags::IGNORE_UNKNOWN_VARIABLES | ParseFlags::IGNORE_UNKNOWN_FUNCTIONS;
    let parsed = parser.parse(input, &names, flags);
    assert_eq!(parsed.is_ok(), parser.lint(input, &names, flags).is_ok());
    if let Ok(parsed) = parsed {
        let _ = parsed.dump();
    }
});
