// Grammar and diagnostics follow Parser from symfony/expression-language v8.2.1 (MIT).
use std::collections::HashMap;
use std::ops::{BitOr, BitOrAssign};
use std::sync::Arc;

use crate::ast::{Access, Expr, Id};
use crate::lexer::is_name_start;
use crate::{
    Error, Lexer, LimitKind, Limits, Node, ParsedExpression, Token, TokenKind, TokenStream, TokenValue, Value,
};

/// Variable names and aliases passed to Symfony `Parser::parse()`.
#[derive(Clone, Debug, Default)]
pub struct Names {
    pub(crate) entries: Vec<(Option<String>, String)>,
}

impl Names {
    /// Starts with no allowed names.
    pub fn new() -> Self {
        Self::default()
    }

    /// Allows the expression to read the given variable.
    pub fn allow(&mut self, name: impl Into<String>) {
        self.entries.push((None, name.into()));
    }

    /// Exposes a runtime variable under the source name used in the expression.
    pub fn alias(&mut self, runtime_name: impl Into<String>, source_name: impl Into<String>) {
        self.entries.push((Some(runtime_name.into()), source_name.into()));
    }
    pub(crate) fn check_metadata(&self, limits: &Limits) -> Result<(), Error> {
        let lengths = self
            .entries
            .iter()
            .flat_map(|(alias, source)| std::iter::once(source.len()).chain(alias.iter().map(String::len)));
        check_name_metadata(self.entries.len(), lengths, limits)
    }
}

impl<T: Into<String>> FromIterator<T> for Names {
    fn from_iter<I: IntoIterator<Item = T>>(names: I) -> Self {
        Self {
            entries: names.into_iter().map(|name| (None, name.into())).collect(),
        }
    }
}

pub(crate) fn check_name_metadata(
    count: usize,
    lengths: impl Iterator<Item = usize>,
    limits: &Limits,
) -> Result<(), Error> {
    if count > limits.max_collection_len {
        return Err(Error::limit(
            LimitKind::CollectionLength,
            limits.max_collection_len,
        ));
    }
    let mut remaining = limits.max_expression_len;
    for len in lengths {
        remaining = remaining
            .checked_sub(len)
            .ok_or_else(|| Error::limit(LimitKind::ExpressionLength, limits.max_expression_len))?;
    }
    Ok(())
}

/// Symfony `Parser::IGNORE_*` bit flags.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ParseFlags(u8);

impl ParseFlags {
    /// Validate variable names and function names.
    pub const NONE: Self = Self(0);
    /// Allow unresolved variable names in the syntax tree.
    pub const IGNORE_UNKNOWN_VARIABLES: Self = Self(1);
    /// Allow unresolved function names in the syntax tree.
    pub const IGNORE_UNKNOWN_FUNCTIONS: Self = Self(2);

    /// Returns the integer used in Symfony cache keys.
    pub fn bits(self) -> u8 {
        self.0
    }

    /// Checks whether all the requested flags are enabled.
    pub fn contains(self, flags: Self) -> bool {
        self.0 & flags.0 == flags.0
    }
}

impl BitOr for ParseFlags {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self {
        Self(self.0 | rhs.0)
    }
}

impl BitOrAssign for ParseFlags {
    fn bitor_assign(&mut self, rhs: Self) {
        *self = *self | rhs;
    }
}

/// Symfony `Parser` with an explicit function name list and nesting budget.
#[derive(Clone, Debug)]
pub struct Parser {
    limits: Limits,
    functions: Vec<String>,
}

impl Default for Parser {
    fn default() -> Self {
        Self::new(Limits::default(), ["min", "max", "count"])
    }
}

impl Parser {
    /// Creates a parser with the function names accepted at call sites.
    pub fn new<T: Into<String>>(limits: Limits, functions: impl IntoIterator<Item = T>) -> Self {
        Self {
            limits,
            functions: functions.into_iter().map(Into::into).collect(),
        }
    }

    /// Tokenizes and parses expression source.
    pub fn parse(&self, source: &str, names: &Names, flags: ParseFlags) -> Result<ParsedExpression, Error> {
        self.limits.validate()?;
        let stream = Lexer::new(self.limits.clone()).tokenize(source)?;
        let token_count = stream.tokens.len() - 1;
        let (root, parser_depth) = self.parse_stream(&stream, names, flags)?;
        Ok(ParsedExpression {
            source: source.into(),
            root,
            token_count,
            parser_depth,
            cache_identity: None,
        })
    }

    /// Implements Symfony `Parser::lint()` on source text.
    pub fn lint(&self, source: &str, names: &Names, flags: ParseFlags) -> Result<(), Error> {
        self.parse(source, names, flags).map(|_| ())
    }

    /// Implements Symfony `Parser::parse()` on a token stream.
    pub fn parse_tokens(
        &self,
        stream: &TokenStream,
        names: &Names,
        flags: ParseFlags,
    ) -> Result<Node, Error> {
        self.limits.validate()?;
        for (used, max, kind) in [
            (
                stream.expression.len(),
                self.limits.max_expression_len,
                crate::LimitKind::ExpressionLength,
            ),
            (
                stream.tokens.len() - 1,
                self.limits.max_tokens,
                crate::LimitKind::Tokens,
            ),
        ] {
            if used > max {
                return Err(Error::limit(kind, max));
            }
        }
        self.parse_stream(stream, names, flags).map(|(node, _)| node)
    }

    fn parse_stream(
        &self,
        stream: &TokenStream,
        names: &Names,
        flags: ParseFlags,
    ) -> Result<(Node, usize), Error> {
        names.check_metadata(&self.limits)?;
        State {
            stream,
            position: 0,
            limits: &self.limits,
            functions: &self.functions,
            names,
            flags,
            arena: Vec::new(),
            depths: Vec::new(),
            interned_names: HashMap::new(),
            nesting: 0,
            max_nesting: 0,
            work: vec![Task::Expression(0)],
            results: Vec::new(),
        }
        .run()
    }
}

// Tasks are parser continuations. Keeping them on the heap bounds native stack use even if
// a caller raises the nesting budget or parses on a thread with a small stack.
enum Task {
    Expression(u16),
    Binary(u16, usize),
    JoinBinary(&'static str, Id),
    Conditional,
    JoinCoalesce(Id),
    Then(Id),
    JoinConditional(Id, Option<Id>),
    Restore(usize),
    Primary,
    Unary(&'static str),
    Parenthesis,
    Postfix,
    Index(Id, bool),
    Sequence(Sequence, Vec<Id>),
    SequenceItem(Sequence, Vec<Id>),
    Hash(Vec<(Id, Id)>),
    HashKey(Vec<(Id, Id)>),
    HashValue(Vec<(Id, Id)>, Id),
}

enum Sequence {
    List,
    Function(String),
    Method(Id, String, bool),
}

impl Sequence {
    fn close(&self) -> &'static str {
        match self {
            Self::List => "]",
            _ => ")",
        }
    }

    fn comma_message(&self) -> &'static str {
        match self {
            Self::List => "An array element must be followed by a comma. ",
            _ => "Arguments must be separated by a comma. ",
        }
    }
}

struct State<'a> {
    stream: &'a TokenStream,
    position: usize,
    limits: &'a Limits,
    functions: &'a [String],
    names: &'a Names,
    flags: ParseFlags,
    arena: Vec<Expr>,
    depths: Vec<usize>,
    interned_names: HashMap<String, Arc<str>>,
    nesting: usize,
    max_nesting: usize,
    work: Vec<Task>,
    results: Vec<Id>,
}

impl State<'_> {
    fn run(mut self) -> Result<(Node, usize), Error> {
        while let Some(task) = self.work.pop() {
            match task {
                Task::Expression(precedence) => {
                    let saved = self.nesting;
                    self.enter()?;
                    self.work.extend([
                        Task::Restore(saved),
                        Task::Binary(precedence, saved),
                        Task::Primary,
                    ]);
                }
                Task::Binary(precedence, saved) => {
                    if let Some((op, priority)) =
                        binary_op(self.current()).filter(|&(_, priority)| priority >= precedence)
                    {
                        self.enter()?;
                        self.advance()?;
                        let left = self.result();
                        self.work.extend([
                            Task::Binary(precedence, saved),
                            Task::JoinBinary(op, left),
                            Task::Expression(priority + u16::from(op != "**")),
                        ]);
                    } else if precedence == 0 {
                        self.nesting = saved + 1;
                        self.work.push(Task::Conditional);
                    }
                }
                Task::JoinBinary(op, left) => {
                    let right = self.result();
                    self.push(Expr::Binary(op, left, right));
                }
                Task::Conditional => self.conditional()?,
                Task::JoinCoalesce(left) => {
                    let right = self.result();
                    self.push(Expr::Coalesce(left, right));
                    self.work.push(Task::Conditional);
                }
                Task::Then(condition) => {
                    let yes = self.result();
                    if self.at(":") {
                        self.advance()?;
                        self.work
                            .extend([Task::JoinConditional(condition, Some(yes)), Task::Expression(0)]);
                    } else {
                        self.push(Expr::Constant(Value::Null));
                        self.work.push(Task::JoinConditional(condition, Some(yes)));
                    }
                }
                Task::JoinConditional(condition, yes) => {
                    let no = self.result();
                    self.push(Expr::Conditional(condition, yes, no));
                    self.work.push(Task::Conditional);
                }
                Task::Restore(nesting) => self.nesting = nesting,
                Task::Primary => self.primary()?,
                Task::Unary(op) => {
                    let inner = self.result();
                    self.push(Expr::Unary(op, inner));
                    self.work.push(Task::Postfix);
                }
                Task::Parenthesis => {
                    self.expect(")", "An opened parenthesis is not properly closed. ")?;
                    self.work.push(Task::Postfix);
                }
                Task::Postfix => self.postfix()?,
                Task::Index(receiver, safe) => {
                    self.expect("]", "")?;
                    let key = self.result();
                    self.push(Expr::Access(receiver, Access::Index(key), safe));
                    self.work.push(Task::Postfix);
                }
                Task::Sequence(sequence, items) => self.sequence(sequence, items)?,
                Task::SequenceItem(sequence, mut items) => {
                    items.push(self.result());
                    self.work.push(Task::Sequence(sequence, items));
                }
                Task::Hash(pairs) => self.hash(pairs)?,
                Task::HashKey(pairs) => {
                    let key = self.result();
                    self.expect(":", "A hash key must be followed by a colon (:). ")?;
                    self.work
                        .extend([Task::HashValue(pairs, key), Task::Expression(0)]);
                }
                Task::HashValue(mut pairs, key) => {
                    pairs.push((key, self.result()));
                    self.work.push(Task::Hash(pairs));
                }
            }
        }
        if self.current().kind != TokenKind::Eof {
            return Err(self.unexpected());
        }
        let root = self.result();
        let depth = self.depths[root];
        if depth > self.limits.max_nesting_depth {
            return Err(self.depth_error());
        }
        Ok((
            Node {
                arena: self.arena.into(),
                root,
                depth,
            },
            self.max_nesting,
        ))
    }

    fn primary(&mut self) -> Result<(), Error> {
        let token = self.current().clone();
        if let Some((op, precedence)) = unary_op(&token) {
            self.advance()?;
            self.work.extend([Task::Unary(op), Task::Expression(precedence)]);
            return Ok(());
        }
        if let Some(value) = constant(&token) {
            self.advance()?;
            self.push(Expr::Constant(value));
            return Ok(());
        }
        if token.kind == TokenKind::Name {
            self.advance()?;
            self.name(token)?;
        } else if self.at("(") {
            self.advance()?;
            self.work.extend([Task::Parenthesis, Task::Expression(0)]);
        } else if self.at("[") {
            self.advance()?;
            self.work.push(Task::Sequence(Sequence::List, Vec::new()));
        } else if self.at("{") {
            self.advance()?;
            self.work.push(Task::Hash(Vec::new()));
        } else {
            return Err(self.unexpected());
        }
        Ok(())
    }

    fn name(&mut self, token: Token) -> Result<(), Error> {
        let TokenValue::String(name) = token.value else {
            unreachable!("name tokens have a string payload");
        };
        if self.at("(") {
            if !self.flags.contains(ParseFlags::IGNORE_UNKNOWN_FUNCTIONS) && !self.functions.contains(&name) {
                return Err(suggest(
                    self.syntax(&format!("The function \"{name}\" does not exist"), token.cursor),
                    &name,
                    self.functions.iter().map(String::as_str),
                ));
            }
            self.advance()?;
            self.work
                .push(Task::Sequence(Sequence::Function(name), Vec::new()));
            return Ok(());
        }
        let runtime_name = if self.flags.contains(ParseFlags::IGNORE_UNKNOWN_VARIABLES) {
            self.intern_name(&name)
        } else if let Some((alias, _)) = self.names.entries.iter().find(|(_, source)| source == &name) {
            self.intern_name(alias.as_deref().unwrap_or(name.as_str()))
        } else if self.at("??") {
            let shared = self.intern_name(&name);
            self.push(Expr::Name(shared, true));
            return Ok(());
        } else {
            return Err(suggest(
                self.syntax(&format!("Variable \"{name}\" is not valid"), token.cursor),
                &name,
                self.names.entries.iter().map(|(_, source)| source.as_str()),
            ));
        };
        self.push(Expr::Name(runtime_name, false));
        self.work.push(Task::Postfix);
        Ok(())
    }

    fn intern_name(&mut self, name: &str) -> Arc<str> {
        if let Some(shared) = self.interned_names.get(name) {
            Arc::clone(shared)
        } else {
            let shared: Arc<str> = Arc::from(name);
            self.interned_names.insert(name.to_owned(), Arc::clone(&shared));
            shared
        }
    }

    fn conditional(&mut self) -> Result<(), Error> {
        if self.at("??") {
            self.enter()?;
            self.advance()?;
            let left = self.result();
            self.work.extend([Task::JoinCoalesce(left), Task::Expression(0)]);
        } else if self.at("?") {
            self.enter()?;
            self.advance()?;
            let condition = self.result();
            let next = if self.at(":") {
                self.advance()?;
                Task::JoinConditional(condition, None)
            } else {
                Task::Then(condition)
            };
            self.work.extend([next, Task::Expression(0)]);
        }
        Ok(())
    }

    fn postfix(&mut self) -> Result<(), Error> {
        let dot = self.at(".");
        let safe = self.at("?.");
        let index = self.at("[");
        if !(dot || safe || index) {
            return Ok(());
        }
        self.enter()?;
        self.advance()?;
        let base = self.result();
        if index || (safe && self.at("[")) {
            if safe {
                self.advance()?;
            }
            self.work.extend([Task::Index(base, safe), Task::Expression(0)]);
            return Ok(());
        }
        let token = self.current().clone();
        self.advance()?;
        let name = token.text();
        if token.kind != TokenKind::Name
            && !(token.kind == TokenKind::Operator
                && name.as_bytes().first().is_some_and(|&b| is_name_start(b)))
        {
            return Err(self.syntax("Expected name", token.cursor));
        }
        if self.at("(") {
            self.advance()?;
            self.work.push(Task::Sequence(
                Sequence::Method(base, name.into(), safe),
                Vec::new(),
            ));
        } else {
            self.push(Expr::Access(base, Access::Property(name.into()), safe));
            self.work.push(Task::Postfix);
        }
        Ok(())
    }

    fn sequence(&mut self, sequence: Sequence, items: Vec<Id>) -> Result<(), Error> {
        if !self.at(sequence.close()) && !items.is_empty() {
            self.expect(",", sequence.comma_message())?;
            if self.at(sequence.close()) && !matches!(sequence, Sequence::List) {
                return Err(self.unexpected());
            }
        }
        if self.at(sequence.close()) {
            self.advance()?;
            let expr = match sequence {
                Sequence::List => Expr::List(items),
                Sequence::Function(name) => Expr::Function(name, items),
                Sequence::Method(base, name, safe) => Expr::Access(base, Access::Method(name, items), safe),
            };
            self.push(expr);
            self.work.push(Task::Postfix);
        } else {
            self.work
                .extend([Task::SequenceItem(sequence, items), Task::Expression(0)]);
        }
        Ok(())
    }

    fn hash(&mut self, pairs: Vec<(Id, Id)>) -> Result<(), Error> {
        if !self.at("}") && !pairs.is_empty() {
            self.expect(",", "A hash value must be followed by a comma. ")?;
        }
        if self.at("}") {
            self.advance()?;
            self.push(Expr::Map(pairs));
            self.work.push(Task::Postfix);
            return Ok(());
        }
        self.work.push(Task::HashKey(pairs));
        if self.at("(") {
            self.work.push(Task::Expression(0));
        } else {
            let token = self.current();
            if !matches!(
                token.kind,
                TokenKind::String | TokenKind::Number | TokenKind::Name
            ) {
                let message = format!(
                    "A hash key must be a quoted string, a number, a name, or an expression enclosed in parentheses (unexpected token \"{}\" of value \"{}\"",
                    token.kind, token.value
                );
                return Err(self.syntax(&message, token.cursor));
            }
            let value = token_value(&token.value);
            self.advance()?;
            self.push(Expr::Constant(value));
        }
        Ok(())
    }

    fn push(&mut self, expr: Expr) {
        let depth = |id: Id| self.depths[id];
        let deepest = |args: &[Id]| args.iter().map(|id| depth(*id)).max().unwrap_or(0);
        let children = match &expr {
            Expr::Constant(_) | Expr::Name(..) => 0,
            Expr::Unary(_, child) => depth(*child),
            Expr::Binary(_, left, right) | Expr::Coalesce(left, right) => depth(*left).max(depth(*right)),
            Expr::Conditional(condition, yes, no) => {
                depth(*condition).max(yes.map_or(0, depth)).max(depth(*no))
            }
            Expr::List(items) => deepest(items).max(usize::from(!items.is_empty())),
            Expr::Map(items) => items
                .iter()
                .map(|(k, v)| depth(*k).max(depth(*v)))
                .max()
                .unwrap_or(0),
            Expr::Function(_, args) => 1 + deepest(args),
            Expr::Access(base, access, _) => depth(*base).max(match access {
                Access::Property(_) => 1,
                Access::Index(key) => depth(*key),
                Access::Method(_, args) => 1 + deepest(args),
            }),
        };
        self.results.push(self.arena.len());
        self.depths.push(children + 1);
        self.arena.push(expr);
    }

    fn result(&mut self) -> Id {
        match self.results.pop() {
            Some(id) => id,
            None => unreachable!("each continuation receives its parsed operand"),
        }
    }

    fn current(&self) -> &Token {
        &self.stream.tokens[self.position]
    }

    fn at(&self, text: &str) -> bool {
        let token = self.current();
        token.kind == TokenKind::Punctuation && token.text() == text
    }

    fn advance(&mut self) -> Result<(), Error> {
        if self.current().kind == TokenKind::Eof {
            return Err(self.syntax("Unexpected end of expression", self.current().cursor));
        }
        self.position += 1;
        Ok(())
    }

    fn expect(&mut self, text: &str, context: &str) -> Result<(), Error> {
        if self.at(text) {
            return self.advance();
        }
        let token = self.current();
        Err(self.syntax(&format!(
            "{context}Unexpected token \"{}\" of value \"{}\" (\"punctuation\" expected with value \"{text}\")",
            token.kind, token.value,
        ), token.cursor))
    }

    fn enter(&mut self) -> Result<(), Error> {
        self.nesting += 1;
        self.max_nesting = self.max_nesting.max(self.nesting);
        if self.nesting > self.limits.max_nesting_depth {
            return Err(self.depth_error());
        }
        Ok(())
    }

    fn depth_error(&self) -> Error {
        self.syntax(
            &format!(
                "Expression is nested too deeply, the maximum nesting level is {}",
                self.limits.max_nesting_depth
            ),
            self.current().cursor,
        )
    }

    fn unexpected(&self) -> Error {
        let token = self.current();
        self.syntax(
            &format!("Unexpected token \"{}\" of value \"{}\"", token.kind, token.value),
            token.cursor,
        )
    }

    fn syntax(&self, message: &str, cursor: usize) -> Error {
        Error::syntax(message, cursor, self.stream.expression())
    }
}

fn token_value(value: &TokenValue) -> Value {
    match value {
        TokenValue::Null => Value::Null,
        TokenValue::Int(value) => Value::Int(*value),
        TokenValue::Float(value) => Value::Float(*value),
        TokenValue::String(value) => Value::String(value.clone()),
    }
}

fn constant(token: &Token) -> Option<Value> {
    match token.kind {
        TokenKind::String | TokenKind::Number => Some(token_value(&token.value)),
        TokenKind::Name => match token.text() {
            "true" | "TRUE" => Some(Value::Bool(true)),
            "false" | "FALSE" => Some(Value::Bool(false)),
            "null" | "NULL" => Some(Value::Null),
            _ => None,
        },
        _ => None,
    }
}

fn unary_op(token: &Token) -> Option<(&'static str, u16)> {
    if token.kind != TokenKind::Operator {
        return None;
    }
    Some(match token.text() {
        "not" => ("not", 50),
        "!" => ("!", 50),
        "+" => ("+", 500),
        "-" => ("-", 500),
        "~" => ("~", 500),
        _ => return None,
    })
}

fn binary_op(token: &Token) -> Option<(&'static str, u16)> {
    if token.kind != TokenKind::Operator {
        return None;
    }
    const OPERATORS: &[(&str, u16)] = &[
        ("or", 10),
        ("||", 10),
        ("xor", 12),
        ("and", 15),
        ("&&", 15),
        ("|", 16),
        ("^", 17),
        ("&", 18),
        ("==", 20),
        ("===", 20),
        ("!=", 20),
        ("!==", 20),
        ("<", 20),
        (">", 20),
        (">=", 20),
        ("<=", 20),
        ("not in", 20),
        ("in", 20),
        ("contains", 20),
        ("starts with", 20),
        ("ends with", 20),
        ("matches", 20),
        ("..", 25),
        ("<<", 25),
        (">>", 25),
        ("+", 30),
        ("-", 30),
        ("~", 40),
        ("*", 60),
        ("/", 60),
        ("%", 60),
        ("**", 200),
    ];
    OPERATORS.iter().copied().find(|&(op, _)| token.text() == op)
}

fn suggest<'a>(mut error: Error, subject: &str, proposals: impl Iterator<Item = &'a str>) -> Error {
    let mut best = 3;
    let mut guess = None;
    for proposal in proposals {
        let distance = bounded_distance(subject.as_bytes(), proposal.as_bytes());
        if distance < best {
            guess = Some(proposal);
            best = distance;
        }
    }
    if let (Some(guess), Error::Syntax { message, .. }) = (guess, &mut error) {
        message.push_str(&format!(" Did you mean \"{guess}\"?"));
    }
    error
}

// Suggestions only need distances below three. Evaluate a five-cell diagonal band per row.
fn bounded_distance(a: &[u8], b: &[u8]) -> u8 {
    if a.len().abs_diff(b.len()) > 2 {
        return 3;
    }
    let mut row = [3, 3, 0, 1, 2];
    for (i, &byte) in a.iter().enumerate() {
        let mut next = [3; 5];
        for k in 0..5 {
            let Some(j) = (i + 1 + k).checked_sub(2).filter(|&j| j <= b.len()) else {
                continue;
            };
            next[k] = if j == 0 {
                (i + 1).min(3) as u8
            } else {
                let substitution = row[k] + u8::from(byte != b[j - 1]);
                let deletion = row.get(k + 1).copied().unwrap_or(3) + 1;
                let insertion = k.checked_sub(1).map_or(3, |k| next[k]) + 1;
                substitution.min(deletion).min(insertion).min(3)
            };
        }
        row = next;
    }
    row[b.len() + 2 - a.len()]
}
