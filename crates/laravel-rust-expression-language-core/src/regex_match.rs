// The matches diagnostic follows BinaryNode in symfony/expression-language v8.2.1 (MIT).
use regex::bytes::RegexBuilder;

use crate::{Error, LimitKind, Limits};

pub(crate) fn matches(pattern: &str, subject: &str, limits: &Limits) -> Result<bool, Error> {
    for (used, max, kind) in [
        (
            pattern.len(),
            limits.max_regex_pattern_len,
            LimitKind::RegexPatternLength,
        ),
        (
            subject.len(),
            limits.max_regex_subject_bytes,
            LimitKind::RegexSubjectLength,
        ),
    ] {
        if used > max {
            return Err(Error::limit(kind, max));
        }
    }

    let invalid = |reason: &str| {
        Error::syntax(
            &format!("Regexp \"{pattern}\" passed to \"matches\" is not valid: {reason}"),
            0,
            "",
        )
    };
    let (body, flags) = delimit(pattern).map_err(invalid)?;
    if let Some(flag) = flags.chars().find(|&c| !"imsxuUD".contains(c)) {
        return Err(invalid(&format!("Unknown modifier '{flag}'")));
    }
    let body = if flags.contains(['D', 'm']) {
        body.into()
    } else {
        final_newline_anchors(body, flags.contains('x'))
    };
    let compiled = RegexBuilder::new(&body)
        .case_insensitive(flags.contains('i'))
        .multi_line(flags.contains('m'))
        .dot_matches_new_line(flags.contains('s'))
        .ignore_whitespace(flags.contains('x'))
        .unicode(flags.contains('u'))
        .swap_greed(flags.contains('U'))
        .size_limit(limits.max_regex_size_bytes)
        .dfa_size_limit(limits.max_regex_dfa_size_bytes)
        .build()
        .map_err(|error| {
            if matches!(error, regex::Error::CompiledTooBig(_)) {
                Error::limit(LimitKind::RegexSize, limits.max_regex_size_bytes)
            } else {
                invalid(&error.to_string())
            }
        })?;
    Ok(compiled.is_match(subject.as_bytes()))
}

fn delimit(pattern: &str) -> Result<(&str, &str), &'static str> {
    let pattern = pattern.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == '\x0b');
    let mut chars = pattern.char_indices();
    let Some((_, open)) = chars.next() else {
        return Err("Empty regular expression");
    };
    if open.is_ascii_alphanumeric() || matches!(open, '\\' | '\0') {
        return Err("Delimiter must not be alphanumeric, backslash, or NUL byte");
    }
    let close = match open {
        '(' => ')',
        '[' => ']',
        '{' => '}',
        '<' => '>',
        other => other,
    };
    let mut depth = 1;
    while let Some((i, c)) = chars.next() {
        if c == '\\' {
            chars.next();
        } else if c == close {
            depth -= 1;
            if depth == 0 {
                return Ok((
                    &pattern[open.len_utf8()..i],
                    pattern[i + close.len_utf8()..].trim_end(),
                ));
            }
        } else if c == open {
            depth += 1;
        }
    }
    Err("No ending delimiter found")
}

// A terminal dollar may also match immediately before a final LF in PCRE.
fn final_newline_anchors(body: &str, extended: bool) -> String {
    let mut output = String::new();
    let mut escaped = false;
    let mut class = false;
    let mut comment = false;
    for c in body.chars() {
        if escaped {
            escaped = false;
        } else if comment {
            comment = c != '\n';
        } else {
            match c {
                '\\' => escaped = true,
                '[' => class = true,
                ']' => class = false,
                '#' if extended && !class => comment = true,
                '$' if !class => {
                    output.push_str("(?:\\n?\\z)");
                    continue;
                }
                _ => {}
            }
        }
        output.push(c);
    }
    output
}
