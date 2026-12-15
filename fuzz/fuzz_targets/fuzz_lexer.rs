#![no_main]
#![forbid(unsafe_code)]

use laravel_rust_expression_language_core::{Lexer, TokenKind};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|input: &str| {
    if let Ok(stream) = Lexer::default().tokenize(input) {
        let tokens = stream.tokens();
        assert!(tokens.windows(2).all(|pair| pair[0].cursor < pair[1].cursor));
        assert!(
            tokens
                .last()
                .is_some_and(|token| { token.kind == TokenKind::Eof && token.cursor == input.len() + 1 })
        );
    }
});
