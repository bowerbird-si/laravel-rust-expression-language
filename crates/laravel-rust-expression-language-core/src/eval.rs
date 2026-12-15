// Access and null coalescing follow Symfony's GetAttrNode and NullCoalesceNode,
// from symfony/expression-language v8.2.1 (MIT).
use std::borrow::Cow;

use crate::ast::{Access, Expr, Id};
use crate::language::FunctionTable;
use crate::operators::{binary, charge, unary};
use crate::value::{OrderedMap, missing_method};
use crate::{Error, LimitKind, Limits, Node, Value, Variables};

pub(crate) fn evaluate(
    node: &Node,
    variables: &Variables,
    functions: &FunctionTable,
    limits: &Limits,
) -> Result<Value, Error> {
    Evaluation {
        node,
        variables,
        functions,
        limits,
        remaining: limits.max_eval_steps,
        work: vec![Task::Read(node.root, false)],
        values: Vec::new(),
    }
    .run()
}

// A null-safe short circuit belongs to the access chain that produced it. Ordinary
// operators consume the underlying null without propagating the chain marker.
struct ResultValue<'a> {
    value: Cow<'a, Value>,
    short_circuit: bool,
}

enum Task<'a> {
    Read(Id, bool),
    Unary(&'a str),
    BinaryLeft(&'a str, Id),
    BinaryRight(&'a str, Cow<'a, Value>),
    Coalesce(Id),
    EndChain,
    Conditional(Option<Id>, Id),
    List(usize),
    MapKey(&'a [(Id, Id)], OrderedMap, Id),
    MapValue(&'a [(Id, Id)], OrderedMap, crate::MapKey),
    Function(&'a crate::ExpressionFunction, usize),
    Receiver(Id, &'a Access, bool, bool),
    Index(Cow<'a, Value>, bool),
    Method(std::sync::Arc<dyn crate::ObjectAccessor>, &'a str, usize),
}

struct Evaluation<'a> {
    node: &'a Node,
    variables: &'a Variables,
    functions: &'a FunctionTable,
    limits: &'a Limits,
    remaining: usize,
    work: Vec<Task<'a>>,
    values: Vec<ResultValue<'a>>,
}

impl<'a> Evaluation<'a> {
    fn run(mut self) -> Result<Value, Error> {
        while let Some(task) = self.work.pop() {
            match task {
                Task::Read(id, coalesce) => self.read(id, coalesce)?,
                Task::Unary(op) => {
                    let result = unary(op, &self.value())?;
                    self.checked_value(result)?;
                }
                Task::BinaryLeft(op, right) => self.binary_left(op, right),
                Task::BinaryRight(op, left) => {
                    let right = self.value();
                    let value = binary(op, &left, &right, self.limits, &mut self.remaining)?;
                    self.checked_value(value)?;
                }
                Task::Coalesce(fallback) => {
                    let value = self.value();
                    if matches!(*value, Value::Null) {
                        self.work.extend([Task::EndChain, Task::Read(fallback, false)]);
                    } else {
                        self.push(value);
                    }
                }
                Task::EndChain => {
                    let value = self.value();
                    self.push(value);
                }
                Task::Conditional(yes, no) => {
                    let condition = self.value();
                    if !condition.is_truthy() {
                        self.work.extend([Task::EndChain, Task::Read(no, false)]);
                    } else if let Some(yes) = yes {
                        self.work.extend([Task::EndChain, Task::Read(yes, false)]);
                    } else {
                        self.push(condition);
                    }
                }
                Task::List(len) => {
                    let values = self.args(len);
                    self.checked_value(Value::List(values))?;
                }
                Task::MapKey(rest, map, value) => {
                    let key = self.value().to_array_key()?;
                    self.work
                        .extend([Task::MapValue(rest, map, key), Task::Read(value, false)]);
                }
                Task::MapValue(rest, mut map, key) => {
                    map.insert(key, self.value().into_owned());
                    self.map_next(rest, map)?;
                }
                Task::Function(function, len) => {
                    let args = self.args(len);
                    let value = function.invoke(self.variables, &args, self.limits, &mut self.remaining)?;
                    self.checked_value(value)?;
                }
                Task::Receiver(base, access, safe, coalesce) => {
                    self.receiver(base, access, safe, coalesce)?
                }
                Task::Index(array, coalesce) => {
                    let key = self.value().to_array_key()?;
                    self.index(array, &key, coalesce)?;
                }
                Task::Method(object, name, len) => {
                    let args = self.args(len);
                    let value = object.call_method(name, &args)?;
                    self.checked_value(value)?;
                }
            }
        }
        Ok(self.value().into_owned())
    }

    fn read(&mut self, id: Id, coalesce: bool) -> Result<(), Error> {
        charge(&mut self.remaining, 1, self.limits)?;
        match &self.node.arena[id] {
            Expr::Constant(value) => self.borrowed(value)?,
            Expr::Name(name, guarded) => match self.variables.get(name) {
                Some(value) => self.borrowed(value)?,
                None if *guarded || coalesce => self.push(Cow::Owned(Value::Null)),
                None => return Err(Error::runtime(format!("Variable \"{name}\" is not defined."))),
            },
            Expr::Unary(op, inner) => self.work.extend([Task::Unary(op), Task::Read(*inner, false)]),
            Expr::Binary(op, left, right) => {
                self.work
                    .extend([Task::BinaryLeft(op, *right), Task::Read(*left, false)]);
            }
            Expr::Coalesce(left, right) => self
                .work
                .extend([Task::Coalesce(*right), Task::Read(*left, true)]),
            Expr::Conditional(cond, yes, no) => {
                self.work
                    .extend([Task::Conditional(*yes, *no), Task::Read(*cond, false)]);
            }
            Expr::List(items) => self.schedule_args(items, Task::List(items.len()))?,
            Expr::Map(pairs) => {
                self.collection_limit(pairs.len())?;
                self.map_next(pairs, OrderedMap::default())?;
            }
            Expr::Function(name, args) => {
                let function = self
                    .functions
                    .get(name.as_str())
                    .ok_or_else(|| Error::runtime(format!("The function \"{name}\" does not exist.")))?;
                self.schedule_args(args, Task::Function(function, args.len()))?;
            }
            Expr::Access(base, access, safe) => {
                // Method receivers are read normally even when a later segment is coalesced.
                let guard_base = coalesce && !matches!(access, Access::Method(..));
                self.work.extend([
                    Task::Receiver(*base, access, *safe, coalesce),
                    Task::Read(*base, guard_base),
                ]);
            }
        }
        Ok(())
    }

    fn binary_left(&mut self, op: &'a str, right: Id) {
        let left = self.value();
        match op {
            "or" | "||" if left.is_truthy() => self.push(Cow::Owned(Value::Bool(true))),
            "and" | "&&" if !left.is_truthy() => self.push(Cow::Owned(Value::Bool(false))),
            _ => self
                .work
                .extend([Task::BinaryRight(op, left), Task::Read(right, false)]),
        }
    }

    fn map_next(&mut self, pairs: &'a [(Id, Id)], map: OrderedMap) -> Result<(), Error> {
        if let Some((&(key, value), rest)) = pairs.split_first() {
            self.work
                .extend([Task::MapKey(rest, map, value), Task::Read(key, false)]);
        } else {
            self.checked_value(map.into_value())?;
        }
        Ok(())
    }

    fn receiver(&mut self, base: Id, access: &'a Access, safe: bool, coalesce: bool) -> Result<(), Error> {
        let ResultValue { value, short_circuit } = self.pop();
        if matches!(*value, Value::Null)
            && (safe || short_circuit || (coalesce && matches!(access, Access::Property(_))))
        {
            self.values.push(ResultValue {
                value,
                short_circuit: true,
            });
            return Ok(());
        }
        match access {
            Access::Property(name) => {
                let property = match value.as_ref() {
                    Value::Object(object) => match coalesce {
                        true if !object.has_property(name)? => None,
                        _ => object.get_property(name)?,
                    },
                    Value::Enum(case) => case.property(name),
                    _ if coalesce => None,
                    _ => {
                        return Err(Error::runtime(format!(
                            "Unable to get property \"{name}\" of non-object \"{}\".",
                            self.node.dump_from(base)
                        )));
                    }
                };
                self.checked_value(property.unwrap_or(Value::Null))?;
            }
            Access::Method(name, args) => {
                let object = match value.as_ref() {
                    Value::Object(object) if object.has_method(name) => object.clone(),
                    Value::Object(object) => return Err(missing_method(name, object.type_name())),
                    Value::Enum(case) => return Err(missing_method(name, case.class())),
                    _ => {
                        return Err(Error::runtime(format!(
                            "Unable to call method \"{name}\" of non-object \"{}\".",
                            self.node.dump_from(base)
                        )));
                    }
                };
                self.schedule_args(args, Task::Method(object, name, args.len()))?;
            }
            Access::Index(key) => {
                if !(matches!(*value, Value::List(_) | Value::Map(_))
                    || (coalesce && !matches!(*value, Value::Object(_) | Value::Enum(_))))
                {
                    return Err(Error::runtime(format!(
                        "Unable to get an item of non-array \"{}\".",
                        self.node.dump_from(base)
                    )));
                }
                self.work
                    .extend([Task::Index(value, coalesce), Task::Read(*key, false)]);
            }
        }
        Ok(())
    }

    fn index(&mut self, array: Cow<'a, Value>, key: &crate::MapKey, coalesce: bool) -> Result<(), Error> {
        use crate::value::KeyRef;
        let key = key.as_ref();
        if let Value::String(text) = array.as_ref()
            && coalesce
        {
            let offset = match key {
                KeyRef::Int(n) => Some(n),
                KeyRef::String(s) => s.trim().parse::<i64>().ok(),
            };
            let item = offset.and_then(|n| {
                let index = if n < 0 {
                    text.len().checked_sub(n.unsigned_abs() as usize)
                } else {
                    Some(n as usize)
                };
                index
                    .and_then(|i| text.as_bytes().get(i))
                    .map(|&b| Value::String(String::from_utf8_lossy(&[b]).into_owned()))
            });
            self.checked_value(item.unwrap_or(Value::Null))?;
            return Ok(());
        }
        let position = |value: &Value, remaining: &mut usize| -> Result<Option<usize>, Error> {
            Ok(match value {
                Value::List(items) => match key {
                    KeyRef::Int(n) => usize::try_from(n).ok().filter(|&i| i < items.len()),
                    KeyRef::String(_) => None,
                },
                Value::Map(items) => {
                    let mut found = None;
                    for (i, (candidate, _)) in items.iter().enumerate() {
                        charge(remaining, 1, self.limits)?;
                        if candidate.as_ref() == key {
                            found = Some(i);
                            break;
                        }
                    }
                    found
                }
                _ => None,
            })
        };
        let Some(position) = position(&array, &mut self.remaining)? else {
            self.push(Cow::Owned(Value::Null));
            return Ok(());
        };
        let value = match array {
            Cow::Borrowed(Value::List(items)) => Cow::Borrowed(&items[position]),
            Cow::Borrowed(Value::Map(items)) => Cow::Borrowed(&items[position].1),
            Cow::Owned(Value::List(mut items)) => Cow::Owned(items.swap_remove(position)),
            Cow::Owned(Value::Map(mut items)) => Cow::Owned(items.swap_remove(position).1),
            _ => unreachable!("only arrays have a matching entry"),
        };
        self.push(value);
        Ok(())
    }

    fn schedule_args(&mut self, args: &'a [Id], end: Task<'a>) -> Result<(), Error> {
        self.collection_limit(args.len())?;
        self.work.push(end);
        self.work
            .extend(args.iter().rev().map(|id| Task::Read(*id, false)));
        Ok(())
    }

    fn args(&mut self, len: usize) -> Vec<Value> {
        let start = self.values.len() - len;
        self.values
            .drain(start..)
            .map(|result| result.value.into_owned())
            .collect()
    }

    fn pop(&mut self) -> ResultValue<'a> {
        match self.values.pop() {
            Some(value) => value,
            None => unreachable!("each continuation receives its evaluated operand"),
        }
    }

    fn value(&mut self) -> Cow<'a, Value> {
        self.pop().value
    }

    fn push(&mut self, value: Cow<'a, Value>) {
        self.values.push(ResultValue {
            value,
            short_circuit: false,
        });
    }

    fn borrowed(&mut self, value: &'a Value) -> Result<(), Error> {
        self.check(value)?;
        self.push(Cow::Borrowed(value));
        Ok(())
    }

    fn checked_value(&mut self, value: Value) -> Result<(), Error> {
        let check = self.check(&value);
        if let Err(error) = check {
            // Callback values may be arbitrarily deep. Drain their arrays without recursive drops.
            let mut work = vec![value];
            while let Some(value) = work.pop() {
                match value {
                    Value::List(values) => work.extend(values),
                    Value::Map(values) => work.extend(values.into_iter().map(|(_, value)| value)),
                    _ => {}
                }
            }
            return Err(error);
        }
        self.push(Cow::Owned(value));
        Ok(())
    }

    fn check(&mut self, value: &Value) -> Result<(), Error> {
        // Value's public vectors and derived Clone use Rust's stack. Bound their depth even when
        // callers configure the heap-backed parser to accept deeper expressions.
        let max_depth = self.limits.max_nesting_depth.min(256);
        let mut work = vec![(value, 1)];
        while let Some((value, depth)) = work.pop() {
            if depth > max_depth {
                return Err(Error::limit(LimitKind::NestingDepth, max_depth));
            }
            match value {
                Value::List(items) => {
                    self.collection_limit(items.len())?;
                    charge(&mut self.remaining, items.len(), self.limits)?;
                    work.extend(items.iter().map(|item| (item, depth + 1)));
                }
                Value::Map(items) => {
                    self.collection_limit(items.len())?;
                    charge(&mut self.remaining, items.len(), self.limits)?;
                    for (key, item) in items {
                        if let crate::MapKey::String(key) = key {
                            self.check_string(key.len())?;
                        }
                        work.push((item, depth + 1));
                    }
                }
                Value::String(text) => self.check_string(text.len())?,
                Value::Enum(case) => {
                    self.check_string(case.class().len())?;
                    self.check_string(case.name().len())?;
                    if let Some(crate::MapKey::String(text)) = case.value() {
                        self.check_string(text.len())?;
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn collection_limit(&self, len: usize) -> Result<(), Error> {
        if len > self.limits.max_collection_len {
            return Err(Error::limit(
                LimitKind::CollectionLength,
                self.limits.max_collection_len,
            ));
        }
        Ok(())
    }

    fn check_string(&mut self, len: usize) -> Result<(), Error> {
        if len > self.limits.max_string_len {
            return Err(Error::limit(LimitKind::StringLength, self.limits.max_string_len));
        }
        // Meter bulk string work as well as AST visits. Repeated reads of one large string
        // can otherwise produce a collection with thousands of owned copies.
        charge(&mut self.remaining, len / 4096, self.limits)
    }
}
