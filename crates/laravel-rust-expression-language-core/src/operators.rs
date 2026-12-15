// Operators follow BinaryNode and UnaryNode from symfony/expression-language v8.2.1 (MIT).
use std::cmp::Ordering;

use crate::value::{OrderedMap, float_to_int, numeric_string, php_cmp_budgeted, strict_eq_budgeted};
use crate::{Error, LimitKind, Limits, Value};

pub(crate) fn unary(op: &str, value: &Value, limits: &Limits) -> Result<Value, Error> {
    Ok(match op {
        "!" | "not" => Value::Bool(!value.is_truthy()),
        "~" => match value {
            Value::String(s) => byte_string(s.bytes().map(|b| !b), limits)?,
            _ => Value::Int(!bit_integer(value, op)?),
        },
        "+" => number(value).ok_or_else(|| unsupported_unary(op, value))?,
        "-" => match number(value).ok_or_else(|| unsupported_unary(op, value))? {
            Value::Int(n) => n
                .checked_neg()
                .map_or_else(|| Value::Float(-(n as f64)), Value::Int),
            Value::Float(n) => Value::Float(-n),
            _ => unreachable!("number returns a numeric value"),
        },
        _ => unreachable!("parser recognizes only supported unary operators"),
    })
}

pub(crate) fn binary(
    op: &str,
    a: &Value,
    b: &Value,
    limits: &Limits,
    remaining: &mut usize,
) -> Result<Value, Error> {
    Ok(match op {
        "or" | "||" => Value::Bool(a.is_truthy() || b.is_truthy()),
        "and" | "&&" => Value::Bool(a.is_truthy() && b.is_truthy()),
        "xor" => Value::Bool(a.is_truthy() ^ b.is_truthy()),
        "===" => Value::Bool(strict_eq_budgeted(a, b, limits, remaining)?),
        "!==" => Value::Bool(!strict_eq_budgeted(a, b, limits, remaining)?),
        "==" => Value::Bool(php_cmp_budgeted(a, b, limits, remaining)? == Some(Ordering::Equal)),
        "!=" => Value::Bool(php_cmp_budgeted(a, b, limits, remaining)? != Some(Ordering::Equal)),
        "<" => Value::Bool(php_cmp_budgeted(a, b, limits, remaining)? == Some(Ordering::Less)),
        ">" => Value::Bool(php_cmp_budgeted(b, a, limits, remaining)? == Some(Ordering::Less)),
        "<=" => Value::Bool(matches!(
            php_cmp_budgeted(a, b, limits, remaining)?,
            Some(Ordering::Less | Ordering::Equal)
        )),
        ">=" => Value::Bool(matches!(
            php_cmp_budgeted(b, a, limits, remaining)?,
            Some(Ordering::Less | Ordering::Equal)
        )),
        "|" | "&" | "^" | "<<" | ">>" => bitwise(op, a, b, limits)?,
        "+" | "-" | "*" | "/" | "%" | "**" => arithmetic(op, a, b, limits, remaining)?,
        "~" => {
            let a = a.to_php_string()?;
            let b = b.to_php_string()?;
            let len = a.len().saturating_add(b.len());
            if len > limits.max_string_len {
                return Err(Error::limit(LimitKind::StringLength, limits.max_string_len));
            }
            let mut out = String::with_capacity(len);
            out.push_str(&a);
            out.push_str(&b);
            Value::String(out)
        }
        "contains" | "starts with" | "ends with" => {
            let a = string_argument(a, op)?;
            let b = string_argument(b, op)?;
            Value::Bool(match op {
                "contains" => a.contains(b.as_ref()),
                "starts with" => a.starts_with(b.as_ref()),
                _ => a.ends_with(b.as_ref()),
            })
        }
        "in" | "not in" => {
            let mut entries = b.entries().ok_or_else(|| {
                Error::type_error(format!(
                    "in_array(): Argument #2 ($haystack) must be of type array, {} given",
                    b.type_name()
                ))
            })?;
            let mut found = false;
            for (_, entry) in entries.by_ref() {
                charge(remaining, 1, limits)?;
                if strict_eq_budgeted(a, entry, limits, remaining)? {
                    found = true;
                    break;
                }
            }
            Value::Bool(found == (op == "in"))
        }
        ".." => range(a, b, limits, remaining)?,
        "matches" => Value::Int(i64::from(crate::regex_match::matches(
            &string_argument(b, "matches")?,
            &string_argument(a, "matches")?,
            limits,
        )?)),
        _ => unreachable!("parser recognizes only supported binary operators"),
    })
}

pub(crate) fn charge(remaining: &mut usize, amount: usize, limits: &Limits) -> Result<(), Error> {
    *remaining = remaining
        .checked_sub(amount)
        .ok_or_else(|| Error::limit(LimitKind::EvalSteps, limits.max_eval_steps))?;
    Ok(())
}

pub(crate) fn string_argument<'a>(
    value: &'a Value,
    function: &str,
) -> Result<std::borrow::Cow<'a, str>, Error> {
    match value {
        Value::List(_) | Value::Map(_) => Err(Error::type_error(format!(
            "{function} expects a string, array given"
        ))),
        _ => value.to_php_string(),
    }
}

fn unsupported_unary(op: &str, value: &Value) -> Error {
    Error::type_error(format!("Unsupported operand types: {op}{}", value.type_name()))
}

fn unsupported(op: &str, a: &Value, b: &Value) -> Error {
    Error::type_error(format!(
        "Unsupported operand types: {} {op} {}",
        a.type_name(),
        b.type_name()
    ))
}

fn number(value: &Value) -> Option<Value> {
    match value {
        Value::Int(n) => Some(Value::Int(*n)),
        Value::Float(n) => Some(Value::Float(*n)),
        Value::Bool(n) => Some(Value::Int(i64::from(*n))),
        Value::Null => Some(Value::Int(0)),
        Value::String(text) => numeric_string(text).or_else(|| numeric_prefix(text)),
        _ => None,
    }
}

fn numeric_prefix(text: &str) -> Option<Value> {
    let text = text.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == '\x0b');
    let bytes = text.as_bytes();
    let mut end = usize::from(matches!(bytes.first(), Some(b'+' | b'-')));
    while bytes.get(end).is_some_and(u8::is_ascii_digit) {
        end += 1;
    }
    if bytes.get(end) == Some(&b'.') {
        end += 1;
        while bytes.get(end).is_some_and(u8::is_ascii_digit) {
            end += 1;
        }
    }
    if matches!(bytes.get(end), Some(b'e' | b'E')) {
        let start = end + 1 + usize::from(matches!(bytes.get(end + 1), Some(b'+' | b'-')));
        let digits = bytes[start..].iter().take_while(|b| b.is_ascii_digit()).count();
        if digits > 0 {
            end = start + digits;
        }
    }
    numeric_string(&text[..end])
}

fn bit_integer(value: &Value, op: &str) -> Result<i64, Error> {
    match number(value) {
        Some(Value::Int(n)) => Ok(n),
        Some(Value::Float(n)) => Ok(float_to_int(n)),
        _ => Err(unsupported_unary(op, value)),
    }
}

fn bitwise(op: &str, a: &Value, b: &Value, limits: &Limits) -> Result<Value, Error> {
    let join = |a, b| match op {
        "|" => a | b,
        "&" => a & b,
        _ => a ^ b,
    };
    if let (Value::String(a), Value::String(b)) = (a, b)
        && matches!(op, "|" | "&" | "^")
    {
        let head = a.bytes().zip(b.bytes()).map(|(a, b)| join(a, b));
        let longer = if a.len() > b.len() { a } else { b };
        let tail = if op == "|" {
            &longer.as_bytes()[a.len().min(b.len())..]
        } else {
            &[]
        };
        return byte_string(head.chain(tail.iter().copied()), limits);
    }
    let (Ok(a), Ok(b)) = (bit_integer(a, op), bit_integer(b, op)) else {
        return Err(unsupported(op, a, b));
    };
    let value = match op {
        "<<" | ">>" if b < 0 => return Err(Error::runtime("Bit shift by negative number")),
        "<<" if b < 64 => a << b,
        "<<" => 0,
        ">>" if b < 64 => a >> b,
        ">>" => a >> 63,
        "|" => a | b,
        "&" => a & b,
        _ => a ^ b,
    };
    Ok(Value::Int(value))
}

fn byte_string(bytes: impl Iterator<Item = u8>, limits: &Limits) -> Result<Value, Error> {
    // The raw result is bounded by the longest input. Measure replacement expansion
    // before allocating the UTF-8 output.
    let mut raw = Vec::with_capacity(bytes.size_hint().0);
    raw.extend(bytes);
    let mut len = 0;
    for chunk in raw.utf8_chunks() {
        let added = chunk
            .valid()
            .len()
            .saturating_add(3 * usize::from(!chunk.invalid().is_empty()));
        if added > limits.max_string_len - len {
            return Err(Error::limit(LimitKind::StringLength, limits.max_string_len));
        }
        len += added;
    }
    let mut output = String::with_capacity(len);
    for chunk in raw.utf8_chunks() {
        output.push_str(chunk.valid());
        if !chunk.invalid().is_empty() {
            output.push('�');
        }
    }
    Ok(Value::String(output))
}

fn arithmetic(
    op: &str,
    a: &Value,
    b: &Value,
    limits: &Limits,
    remaining: &mut usize,
) -> Result<Value, Error> {
    if op == "+"
        && let (Some(a), Some(b)) = (a.entries(), b.entries())
    {
        charge(remaining, a.len().saturating_add(b.len()), limits)?;
        let mut map = OrderedMap::default();
        for (key, value) in a.chain(b) {
            let key = match key {
                crate::value::KeyRef::Int(n) => crate::MapKey::Int(n),
                crate::value::KeyRef::String(s) => crate::MapKey::String(s.into()),
            };
            map.insert_if_absent(key, value, limits.max_collection_len)?;
        }
        return Ok(map.into_value());
    }
    let (Some(left), Some(right)) = (number(a), number(b)) else {
        return Err(unsupported(op, a, b));
    };
    if op == "%" {
        let a = to_int(&left);
        let b = to_int(&right);
        if b == 0 {
            return Err(Error::DivisionByZero {
                message: "Modulo by zero.".into(),
            });
        }
        return Ok(Value::Int(a.checked_rem(b).unwrap_or(0)));
    }
    if op == "/" && to_float(&right) == 0.0 {
        return Err(Error::DivisionByZero {
            message: "Division by zero.".into(),
        });
    }

    if let (Value::Int(a), Value::Int(b)) = (&left, &right) {
        let integer = match op {
            "+" => a.checked_add(*b),
            "-" => a.checked_sub(*b),
            "*" => a.checked_mul(*b),
            "/" if a.checked_rem(*b) == Some(0) => a.checked_div(*b),
            "**" => integer_power(*a, *b),
            _ => None,
        };
        if let Some(integer) = integer {
            return Ok(Value::Int(integer));
        }
    }
    let a = to_float(&left);
    let b = to_float(&right);
    Ok(Value::Float(match op {
        "+" => a + b,
        "-" => a - b,
        "*" => a * b,
        "/" => a / b,
        "**" => a.powf(b),
        _ => unreachable!("numeric operator"),
    }))
}

fn integer_power(a: i64, b: i64) -> Option<i64> {
    match (a, b) {
        (_, b) if b < 0 => None,
        (0, 0) => Some(1),
        (0 | 1, _) => Some(a),
        (-1, b) => Some(if b % 2 == 0 { 1 } else { -1 }),
        _ => a.checked_pow(b.try_into().ok()?),
    }
}

fn to_float(value: &Value) -> f64 {
    match value {
        Value::Int(n) => *n as f64,
        Value::Float(n) => *n,
        _ => unreachable!("numeric operand"),
    }
}

fn to_int(value: &Value) -> i64 {
    match value {
        Value::Int(n) => *n,
        Value::Float(n) => float_to_int(*n),
        _ => unreachable!("numeric operand"),
    }
}

fn range(a: &Value, b: &Value, limits: &Limits, remaining: &mut usize) -> Result<Value, Error> {
    let (start, end, characters) = match (a, b) {
        (Value::String(a), Value::String(b)) if a.len() == 1 && b.len() == 1 => {
            (i64::from(a.as_bytes()[0]), i64::from(b.as_bytes()[0]), true)
        }
        _ => match (number(a), number(b)) {
            (Some(Value::Int(a)), Some(Value::Int(b))) => (a, b, false),
            (Some(a), Some(b)) => return float_range(to_float(&a), to_float(&b), limits, remaining),
            _ => {
                return Err(Error::type_error(
                    "range() expects numeric or single-character endpoints",
                ));
            }
        },
    };
    let len = u128::from(start.abs_diff(end)) + 1;
    let len = usize::try_from(len).map_err(|_| Error::limit(LimitKind::RangeLength, limits.max_range_len))?;
    range_budget(len, limits, remaining)?;
    let mut out = Vec::with_capacity(len);
    let step = if start <= end { 1 } else { -1 };
    let mut value = start;
    for _ in 0..len {
        out.push(if characters {
            Value::String(char::from(value as u8).to_string())
        } else {
            Value::Int(value)
        });
        value = value.wrapping_add(step);
    }
    Ok(Value::List(out))
}

fn float_range(start: f64, end: f64, limits: &Limits, remaining: &mut usize) -> Result<Value, Error> {
    let distance = (start - end).abs();
    if distance > 0.0 && distance < 1.0 {
        return Err(Error::InvalidArgument {
            message: "range(): Argument #3 ($step) must be less than the range spanned by argument #1 ($start) and argument #2 ($end)".into(),
        });
    }
    let len = distance.floor() + 1.0;
    if !len.is_finite() || len >= usize::MAX as f64 {
        return Err(Error::limit(LimitKind::RangeLength, limits.max_range_len));
    }
    let len = len as usize;
    range_budget(len, limits, remaining)?;
    let step = if start <= end { 1.0 } else { -1.0 };
    Ok(Value::List(
        (0..len).map(|i| Value::Float(start + step * i as f64)).collect(),
    ))
}

fn range_budget(len: usize, limits: &Limits, remaining: &mut usize) -> Result<(), Error> {
    if len > limits.max_range_len {
        return Err(Error::limit(LimitKind::RangeLength, limits.max_range_len));
    }
    if len > limits.max_collection_len {
        return Err(Error::limit(
            LimitKind::CollectionLength,
            limits.max_collection_len,
        ));
    }
    charge(remaining, len, limits)
}
