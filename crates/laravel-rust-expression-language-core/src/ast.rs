// Canonical dumps follow Node classes in symfony/expression-language v8.2.1 (MIT).
use std::sync::Arc;

use crate::Value;
use crate::value::float_text;

pub(crate) type Id = usize;

#[derive(Debug)]
pub(crate) enum Expr {
    Constant(Value),
    Name(String, bool),
    Unary(&'static str, Id),
    Binary(&'static str, Id, Id),
    Coalesce(Id, Id),
    Conditional(Id, Option<Id>, Id),
    List(Vec<Id>),
    Map(Vec<(Id, Id)>),
    Function(String, Vec<Id>),
    Access(Id, Access, bool),
}

#[derive(Debug)]
pub(crate) enum Access {
    Property(String),
    Method(String, Vec<Id>),
    Index(Id),
}

/// Symfony `Node` tree, stored in a flat arena so even deep trees drop without recursion.
#[derive(Clone, Debug)]
pub struct Node {
    pub(crate) arena: Arc<[Expr]>,
    pub(crate) root: Id,
    pub(crate) depth: usize,
}

impl Node {
    /// Implements Symfony `Node::dump()`, producing a canonical expression.
    pub fn dump(&self) -> String {
        self.dump_from(self.root)
    }

    pub(crate) fn dump_from(&self, root: Id) -> String {
        enum Piece<'a> {
            Node(Id),
            Text(&'a str),
        }
        use Piece::{Node as Child, Text};
        let mut work = vec![Child(root)];
        let mut result = String::new();
        while let Some(piece) = work.pop() {
            let id = match piece {
                Text(text) => {
                    result.push_str(text);
                    continue;
                }
                Child(id) => id,
            };
            match &self.arena[id] {
                Expr::Constant(value) => dump_constant(value, &mut result),
                Expr::Name(name, guarded) => {
                    result.push_str(name);
                    if *guarded {
                        result.push_str(" ?? null");
                    }
                }
                Expr::Unary(op, child) => {
                    work.extend([Text(")"), Child(*child), Text(" "), Text(op), Text("(")]);
                }
                Expr::Binary(op, left, right) => {
                    work.extend([Text(")"), Child(*right), Text(" "), Text(op), Text(" "), Child(*left), Text("(")]);
                }
                Expr::Coalesce(left, right) => {
                    // A guarded name already dumps as "name ?? null". Re-parsing
                    // that text creates an explicit coalesce with the same guard.
                    let left = match self.arena[*left] {
                        Expr::Coalesce(name, fallback)
                            if matches!(self.arena[name], Expr::Name(_, true))
                                && matches!(self.arena[fallback], Expr::Constant(Value::Null)) =>
                        {
                            name
                        }
                        _ => *left,
                    };
                    work.extend([Text("))"), Child(*right), Text(") ?? ("), Child(left), Text("((")]);
                }
                Expr::Conditional(condition, yes, no) => {
                    work.extend([Text(")"), Child(*no)]);
                    if let Some(yes) = yes {
                        work.extend([Text(" : "), Child(*yes), Text(" ? ")]);
                    } else {
                        work.push(Text(" ?: "));
                    }
                    work.extend([Child(*condition), Text("(")]);
                }
                Expr::Map(pairs) if !pairs.iter().enumerate().all(|(index, (key, _))| {
                    matches!(self.arena[*key], Expr::Constant(Value::Int(n)) if n == index as i64)
                }) => {
                    work.push(Text("}"));
                    for (i, (key, value)) in pairs.iter().enumerate().rev() {
                        work.extend([Child(*value), Text(": ")]);
                        let literal = match self.arena[*key] {
                            Expr::Constant(Value::Int(n)) => n >= 0,
                            Expr::Constant(Value::Float(n)) => n >= 0.0,
                            Expr::Constant(Value::String(_)) => true,
                            _ => false,
                        };
                        if literal {
                            work.push(Child(*key));
                        } else {
                            work.extend([Text(")"), Child(*key), Text("(")]);
                        }
                        if i > 0 {
                            work.push(Text(", "));
                        }
                    }
                    work.push(Text("{"));
                }
                Expr::Map(pairs) => {
                    work.push(Text("]"));
                    for (i, (_, value)) in pairs.iter().enumerate().rev() {
                        work.push(Child(*value));
                        if i > 0 {
                            work.push(Text(", "));
                        }
                    }
                    work.push(Text("["));
                }
                Expr::List(args) | Expr::Function(_, args) => {
                    let (open, close) = match &self.arena[id] {
                        Expr::Function(..) => ("(", ")"),
                        _ => ("[", "]"),
                    };
                    work.push(Text(close));
                    for (i, arg) in args.iter().enumerate().rev() {
                        work.push(Child(*arg));
                        if i > 0 {
                            work.push(Text(", "));
                        }
                    }
                    work.push(Text(open));
                    if let Expr::Function(name, _) = &self.arena[id] {
                        work.push(Text(name));
                    }
                }
                Expr::Access(receiver, access, safe) => {
                    let dot = if *safe { "?." } else { "." };
                    match access {
                        Access::Property(name) => work.extend([Text(name), Text(dot)]),
                        Access::Method(name, args) => {
                            work.push(Text(")"));
                            for (i, arg) in args.iter().enumerate().rev() {
                                work.push(Child(*arg));
                                if i > 0 {
                                    work.push(Text(", "));
                                }
                            }
                            work.extend([Text("("), Text(name), Text(dot)]);
                        }
                        Access::Index(index) => work.extend([
                            Text("]"), Child(*index), Text(if *safe { "?.[" } else { "[" }),
                        ]),
                    }
                    if matches!(self.arena[*receiver], Expr::Constant(_)) {
                        work.extend([Text(")"), Child(*receiver), Text("(")]);
                    } else {
                        work.push(Child(*receiver));
                    }
                }
            }
        }
        result
    }
}

fn dump_constant(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(value) => out.push_str(if *value { "true" } else { "false" }),
        Value::Int(value) => out.push_str(&value.to_string()),
        Value::Float(value) => out.push_str(&float_text(*value, true)),
        Value::String(value) => {
            out.push('"');
            for character in value.chars() {
                let escaped = match character {
                    '\0' => "\\000",
                    '\t' => "\\t",
                    '\n' => "\\n",
                    '\x0b' => "\\v",
                    '\x0c' => "\\f",
                    '\r' => "\\r",
                    '"' => "\\\"",
                    '\\' => "\\\\",
                    _ => {
                        out.push(character);
                        continue;
                    }
                };
                out.push_str(escaped);
            }
            out.push('"');
        }
        _ => unreachable!("parser constants are scalar"),
    }
}

/// Symfony `ParsedExpression`, a reusable and thread-safe expression tree.
#[derive(Clone, Debug)]
pub struct ParsedExpression {
    pub(crate) source: Arc<str>,
    pub(crate) root: Node,
    pub(crate) token_count: usize,
    pub(crate) parser_depth: usize,
    pub(crate) cache_identity: Option<Arc<crate::language::CacheIdentity>>,
}

impl ParsedExpression {
    /// Returns the original expression, equivalent to Symfony's string conversion.
    pub fn expression(&self) -> &str {
        &self.source
    }

    /// Implements Symfony `ParsedExpression::getNodes()`.
    pub fn nodes(&self) -> &Node {
        &self.root
    }

    /// Returns the canonical dump of the root node.
    pub fn dump(&self) -> String {
        self.root.dump()
    }
}
