// The matches diagnostic follows BinaryNode in symfony/expression-language v8.2.1 (MIT).
use std::borrow::Cow;

use regex::bytes::RegexBuilder;
use regex_syntax::ast::{AssertionKind, Ast, Flag, Flags, GroupKind, parse::ParserBuilder};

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
    if let Some(flag) = flags.chars().find(|&c| !"imsxuUDA".contains(c)) {
        return Err(invalid(&format!("Unknown modifier '{flag}'")));
    }
    let body = prepare_pattern(body, flags).map_err(|reason| invalid(&reason))?;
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

fn prepare_pattern<'a>(body: &'a str, flags: &str) -> Result<Cow<'a, str>, String> {
    let anchored = flags.contains('A');
    let rewrite_dollars = !flags.contains(['D', 'm']) && body.contains('$');
    if !anchored && !rewrite_dollars {
        return Ok(Cow::Borrowed(body));
    }

    // Use the regex engine's syntax scanner so escapes, classes (including POSIX
    // classes and leading "]"), inline flags, and extended comments follow its grammar.
    let parsed = ParserBuilder::new()
        .ignore_whitespace(flags.contains('x'))
        .build()
        .parse_with_comments(body)
        .map_err(|error| error.to_string())?;
    let offsets = if rewrite_dollars {
        terminal_dollars(&parsed.ast)?
    } else {
        Vec::new()
    };

    let mut output = String::new();
    if anchored {
        output.push_str(r"\A(?:");
    }
    let mut from = 0;
    for offset in offsets {
        output.push_str(&body[from..offset]);
        output.push_str(r"(?:\n?\z)");
        from = offset + 1;
    }
    output.push_str(&body[from..]);
    if anchored {
        if parsed
            .comments
            .last()
            .is_some_and(|comment| comment.span.end.offset == body.len())
            && !body.ends_with('\n')
        {
            output.push('\n');
        }
        output.push(')');
    }
    Ok(Cow::Owned(output))
}

fn terminal_dollars(ast: &Ast) -> Result<Vec<usize>, &'static str> {
    let changes_anchor_flags = |flags: &Flags| {
        flags.flag_state(Flag::MultiLine).is_some() || flags.flag_state(Flag::IgnoreWhitespace).is_some()
    };
    let mut offsets = Vec::new();
    let mut inline_flags = false;
    let mut non_terminal = false;
    let mut work = vec![(ast, true)];
    while let Some((ast, terminal)) = work.pop() {
        match ast {
            Ast::Assertion(assertion) if assertion.kind == AssertionKind::EndLine => {
                offsets.push(assertion.span.start.offset);
                non_terminal |= !terminal;
            }
            Ast::Flags(flags) => inline_flags |= changes_anchor_flags(&flags.flags),
            Ast::Group(group) => {
                if let GroupKind::NonCapturing(flags) = &group.kind {
                    inline_flags |= changes_anchor_flags(flags);
                }
                // A closing parenthesis terminates the current alternative.
                work.push((&group.ast, true));
            }
            Ast::Alternation(alternation) => {
                let last = alternation.asts.len() - 1;
                work.extend(
                    alternation
                        .asts
                        .iter()
                        .enumerate()
                        .rev()
                        .map(|(i, ast)| (ast, i < last || terminal)),
                );
            }
            Ast::Concat(concat) => {
                let last = concat.asts.len() - 1;
                work.extend(
                    concat
                        .asts
                        .iter()
                        .enumerate()
                        .rev()
                        .map(|(i, ast)| (ast, i == last && terminal)),
                );
            }
            Ast::Repetition(repetition) => work.push((&repetition.ast, false)),
            _ => {}
        }
    }
    if inline_flags && !offsets.is_empty() {
        return Err(r#"scoped (?m)/(?x) with "$" is not supported"#);
    }
    if non_terminal {
        return Err(r#"non-terminal "$" assertion without "D" or "m" modifier is not supported"#);
    }
    Ok(offsets)
}
