// Service, cache key and provider behavior follow symfony/expression-language v8.2.1 (MIT).
use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};

use regex::Regex;

use crate::operators::{charge, string_argument};
use crate::{
    EnumValue, Error, LimitKind, Limits, Names, ParseFlags, ParsedExpression, Parser, Value, Variables,
};

type Callback = dyn Fn(&Variables, &[Value]) -> Result<Value, Error> + Send + Sync;
pub(crate) type FunctionTable = BTreeMap<String, ExpressionFunction>;

/// A named evaluator, equivalent to Symfony's `ExpressionFunction`.
#[derive(Clone)]
pub struct ExpressionFunction {
    name: String,
    evaluator: Evaluator,
}

#[derive(Clone)]
enum Evaluator {
    Callback(Arc<Callback>),
    Min,
    Max,
    Count,
}

impl ExpressionFunction {
    /// Registers a function implementation that receives context and evaluated arguments.
    pub fn new(
        name: impl Into<String>,
        evaluator: impl Fn(&Variables, &[Value]) -> Result<Value, Error> + Send + Sync + 'static,
    ) -> Self {
        Self {
            name: name.into(),
            evaluator: Evaluator::Callback(Arc::new(evaluator)),
        }
    }

    /// Implements Symfony `ExpressionFunction::getName()`.
    pub fn name(&self) -> &str {
        &self.name
    }

    pub(crate) fn invoke(
        &self,
        variables: &Variables,
        args: &[Value],
        limits: &Limits,
        budget: &mut usize,
    ) -> Result<Value, Error> {
        match &self.evaluator {
            Evaluator::Callback(callback) => callback(variables, args),
            Evaluator::Min => extremum("min", Ordering::Less, args, limits, budget),
            Evaluator::Max => extremum("max", Ordering::Greater, args, limits, budget),
            Evaluator::Count => count(args, limits, budget),
        }
    }
}

/// Symfony `ExpressionFunctionProviderInterface`.
pub trait ExpressionFunctionProvider {
    /// Implements Symfony `ExpressionFunctionProviderInterface::getFunctions()`.
    fn functions(&self) -> Vec<ExpressionFunction>;
}

/// Symfony `ConstantFunctionProvider` backed by an explicit registry.
#[derive(Clone, Debug)]
pub struct ConstantFunctionProvider {
    entries: Arc<BTreeMap<String, Value>>,
    allowlist: Option<Regex>,
}

impl ConstantFunctionProvider {
    /// Creates a provider from allowed names/patterns and registered constants or enum cases.
    ///
    /// For example, `"App\\Roles::ROLE_*"` grants access to registered names with that prefix.
    pub fn new<T: Into<String>>(
        allowed: impl IntoIterator<Item = T>,
        entries: BTreeMap<String, Value>,
    ) -> Result<Self, Error> {
        let entries: BTreeMap<_, _> = entries
            .into_iter()
            .map(|(key, value)| (key.strip_prefix('\\').unwrap_or(&key).to_owned(), value))
            .collect();
        let mut patterns = Vec::new();
        for constant in allowed {
            let constant = constant.into();
            let name = constant.trim_start_matches('\\');
            if !name.contains([':', '*'])
                && entries.keys().any(|key| {
                    key.split_once("::")
                        .is_some_and(|(class, _)| class.eq_ignore_ascii_case(name))
                })
            {
                return Err(Error::InvalidArgument {
                    message: format!(
                        "\"{constant}\" is a class name, use \"{constant}::*\" to allow its constants."
                    ),
                });
            }
            // Symfony's trailing possessive quantifier still matches zero characters.
            patterns.push(regex::escape(name).replace("\\*", "[^:]*"));
        }
        let allowlist = if patterns.is_empty() {
            None
        } else {
            let regex = Regex::new(&format!(r"\A(?:{})\z", patterns.join("|"))).map_err(|error| {
                Error::InvalidArgument {
                    message: error.to_string(),
                }
            })?;
            Some(regex)
        };
        Ok(Self {
            entries: Arc::new(entries),
            allowlist,
        })
    }

    /// Forms the PHP registry name for an enum case.
    pub fn enum_name(case: &EnumValue) -> String {
        format!("{}::{}", case.class(), case.name())
    }

    fn lookup(&self, args: &[Value], enumerate: bool) -> Result<Value, Error> {
        let function = if enumerate { "enum" } else { "constant" };
        let [value, ..] = args else {
            return Err(Error::type_error(format!(
                "Too few arguments to function {function}()"
            )));
        };
        let value = string_argument(value, function)?;
        let name = value.strip_prefix('\\').unwrap_or(&value);
        let scope = name.split_once("::").map(|(class, _)| class);
        if name.starts_with('\\')
            || name.ends_with(['\\', '\n', '\r'])
            || name.contains('\0')
            || scope.is_some_and(|scope| {
                ["self", "static", "parent"]
                    .iter()
                    .any(|s| s.eq_ignore_ascii_case(scope))
            })
            || !self
                .allowlist
                .as_ref()
                .is_some_and(|patterns| patterns.is_match(name))
        {
            let kind = if enumerate { "Enum case" } else { "Constant" };
            return Err(Error::runtime(format!("{kind} \"{value}\" is not allowed.")));
        }

        let entry = self
            .entries
            .get(name)
            .ok_or_else(|| Error::runtime(format!("Undefined constant \"{value}\"")))?;
        if enumerate && !matches!(entry, Value::Enum(_)) {
            return Err(Error::type_error(format!(
                "The string \"{value}\" is not the name of a valid enum case."
            )));
        }
        Ok(entry.clone())
    }
}

impl ExpressionFunctionProvider for ConstantFunctionProvider {
    fn functions(&self) -> Vec<ExpressionFunction> {
        let constants = self.clone();
        let cases = self.clone();
        vec![
            ExpressionFunction::new("constant", move |_, args| constants.lookup(args, false)),
            ExpressionFunction::new("enum", move |_, args| cases.lookup(args, true)),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constant_wildcard_matches_an_empty_suffix() -> Result<(), Error> {
        let provider = ConstantFunctionProvider::new(
            ["ROLE_*"],
            BTreeMap::from([
                ("ROLE_".into(), Value::Int(1)),
                ("ROLE_ADMIN".into(), Value::Int(2)),
            ]),
        )?;
        let language = ExpressionLanguage::builder().provider(&provider).build()?;

        assert!(
            language
                .evaluate("constant('ROLE_')", &Variables::new())?
                .strict_eq(&Value::Int(1))
        );
        assert!(
            language
                .evaluate("constant('ROLE_ADMIN')", &Variables::new())?
                .strict_eq(&Value::Int(2))
        );
        Ok(())
    }
}

/// Input supported by Symfony `ExpressionLanguage::parse()`, `lint()`, and `evaluate()`.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub enum ExpressionInput<'a> {
    /// Expression source to parse.
    Source(&'a str),
    /// An existing parsed expression.
    Parsed(&'a ParsedExpression),
}

impl<'a> From<&'a str> for ExpressionInput<'a> {
    fn from(value: &'a str) -> Self {
        Self::Source(value)
    }
}

impl<'a> From<&'a String> for ExpressionInput<'a> {
    fn from(value: &'a String) -> Self {
        Self::Source(value)
    }
}

impl<'a> From<&'a ParsedExpression> for ExpressionInput<'a> {
    fn from(value: &'a ParsedExpression) -> Self {
        Self::Parsed(value)
    }
}

/// Cache interface corresponding to Symfony's PSR-6 cache pool.
///
/// The language maintains a bounded in-process LRU before consulting this cache.
pub trait ExpressionCache: Send + Sync {
    /// Looks up a parsed expression by its Symfony cache key.
    fn get(&self, key: &str) -> Option<ParsedExpression>;

    /// Stores a parsed expression under its Symfony cache key.
    fn insert(&self, key: &str, expression: ParsedExpression);
}

/// Thread-safe least recently used cache for parsed expressions.
pub struct LruExpressionCache {
    capacity: usize,
    entries: Mutex<CacheEntries>,
}

#[derive(Default)]
struct CacheEntries {
    by_key: HashMap<Arc<str>, (u128, ParsedExpression)>,
    by_use: BTreeMap<u128, Arc<str>>,
    revision: u128,
}

impl LruExpressionCache {
    /// Creates a cache with a maximum entry count. Zero disables caching.
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity,
            entries: Mutex::default(),
        }
    }

    /// Returns the number of retained entries.
    pub fn len(&self) -> usize {
        self.entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .by_key
            .len()
    }

    /// Reports whether the cache contains any entries.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl Default for LruExpressionCache {
    fn default() -> Self {
        Self::new(Limits::default().max_cache_entries)
    }
}

impl ExpressionCache for LruExpressionCache {
    fn get(&self, key: &str) -> Option<ParsedExpression> {
        let mut entries = self
            .entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let (key, (previous, expression)) = entries.by_key.remove_entry(key)?;
        entries.by_use.remove(&previous);
        entries.put(key, expression.clone());
        Some(expression)
    }

    fn insert(&self, key: &str, expression: ParsedExpression) {
        if self.capacity == 0 {
            return;
        }
        let mut entries = self
            .entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let key = if let Some((key, (previous, _))) = entries.by_key.remove_entry(key) {
            entries.by_use.remove(&previous);
            key
        } else {
            if entries.by_key.len() == self.capacity
                && let Some((_, oldest)) = entries.by_use.pop_first()
            {
                entries.by_key.remove(&oldest);
            }
            Arc::from(key)
        };
        entries.put(key, expression);
    }
}

impl CacheEntries {
    fn put(&mut self, key: Arc<str>, expression: ParsedExpression) {
        self.revision += 1;
        self.by_use.insert(self.revision, key.clone());
        self.by_key.insert(key, (self.revision, expression));
    }
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct CacheIdentity {
    names: Vec<(Option<String>, String)>,
    functions: Arc<[String]>,
    flags: ParseFlags,
}

/// Rust configuration for Symfony `ExpressionLanguage`.
#[derive(Default)]
#[non_exhaustive]
pub struct ExpressionLanguageBuilder {
    limits: Limits,
    functions: Vec<ExpressionFunction>,
    cache: Option<Arc<dyn ExpressionCache>>,
}

impl ExpressionLanguageBuilder {
    /// Uses the specified limits for subsequent parsing and evaluation.
    #[must_use]
    pub fn limits(mut self, limits: Limits) -> Self {
        self.limits = limits;
        self
    }

    /// Adds an explicitly registered expression function.
    #[must_use]
    pub fn function(mut self, function: ExpressionFunction) -> Self {
        self.functions.push(function);
        self
    }

    /// Adds functions from a Symfony-style provider.
    #[must_use]
    pub fn provider(mut self, provider: &impl ExpressionFunctionProvider) -> Self {
        self.functions.extend(provider.functions());
        self
    }

    /// Sets the external cache consulted after the local LRU.
    #[must_use]
    pub fn cache(mut self, cache: Arc<dyn ExpressionCache>) -> Self {
        self.cache = Some(cache);
        self
    }

    /// Validates configuration and creates an expression language.
    pub fn build(self) -> Result<ExpressionLanguage, Error> {
        self.limits.validate()?;
        Ok(ExpressionLanguage::from_builder(self))
    }
}

/// Symfony `ExpressionLanguage` for parsing, linting and bounded interpretation.
pub struct ExpressionLanguage {
    limits: Limits,
    functions: FunctionTable,
    function_names: Arc<[String]>,
    local: LruExpressionCache,
    external: Option<Arc<dyn ExpressionCache>>,
    started: std::sync::atomic::AtomicBool,
}

impl Default for ExpressionLanguage {
    fn default() -> Self {
        Self::new()
    }
}

impl ExpressionLanguage {
    /// Creates an expression language with default limits and `min`, `max`, and `count`.
    pub fn new() -> Self {
        Self::from_builder(Self::builder())
    }

    /// Starts configuring an expression language.
    pub fn builder() -> ExpressionLanguageBuilder {
        ExpressionLanguageBuilder::default()
    }

    fn from_builder(builder: ExpressionLanguageBuilder) -> Self {
        let mut functions = FunctionTable::new();
        let mut names = Vec::new();
        for (name, evaluator) in [
            ("min", Evaluator::Min),
            ("max", Evaluator::Max),
            ("count", Evaluator::Count),
        ] {
            names.push(name.into());
            functions.insert(
                name.into(),
                ExpressionFunction {
                    name: name.into(),
                    evaluator,
                },
            );
        }
        for function in builder.functions {
            if !functions.contains_key(function.name()) {
                names.push(function.name().into());
            }
            functions.insert(function.name().into(), function);
        }
        Self {
            local: LruExpressionCache::new(builder.limits.max_cache_entries),
            limits: builder.limits,
            functions,
            function_names: names.into(),
            external: builder.cache,
            started: false.into(),
        }
    }

    /// Implements Symfony `ExpressionLanguage::register()` for an evaluator closure.
    pub fn register(
        &mut self,
        name: impl Into<String>,
        evaluator: impl Fn(&Variables, &[Value]) -> Result<Value, Error> + Send + Sync + 'static,
    ) -> Result<(), Error> {
        self.add_function(ExpressionFunction::new(name, evaluator))
    }

    /// Implements Symfony `ExpressionLanguage::addFunction()`.
    pub fn add_function(&mut self, function: ExpressionFunction) -> Result<(), Error> {
        self.check_registration()?;
        self.insert_function(function);
        Ok(())
    }

    /// Implements Symfony `ExpressionLanguage::registerProvider()`.
    pub fn register_provider(&mut self, provider: &impl ExpressionFunctionProvider) -> Result<(), Error> {
        self.check_registration()?;
        for function in provider.functions() {
            self.insert_function(function);
        }
        Ok(())
    }

    fn insert_function(&mut self, function: ExpressionFunction) {
        if !self.functions.contains_key(function.name()) {
            let mut names = self.function_names.to_vec();
            names.push(function.name().into());
            self.function_names = names.into();
        }
        self.functions.insert(function.name().into(), function);
    }

    fn check_registration(&mut self) -> Result<(), Error> {
        if *self.started.get_mut() {
            return Err(Error::Logic {
                message:
                    "Registering functions after calling evaluate(), compile() or parse() is not supported."
                        .into(),
            });
        }
        Ok(())
    }

    /// Implements Symfony `ExpressionLanguage::parse()`, reusing cached source expressions.
    pub fn parse<'a>(
        &self,
        input: impl Into<ExpressionInput<'a>>,
        names: &Names,
        flags: ParseFlags,
    ) -> Result<ParsedExpression, Error> {
        self.started.store(true, std::sync::atomic::Ordering::Relaxed);
        match input.into() {
            ExpressionInput::Parsed(parsed) => {
                self.check_parsed(parsed)?;
                Ok(parsed.clone())
            }
            ExpressionInput::Source(source) => self.parse_source(source, names, flags),
        }
    }

    /// Implements Symfony `ExpressionLanguage::lint()`, validating without using the cache.
    pub fn lint<'a>(
        &self,
        input: impl Into<ExpressionInput<'a>>,
        names: &Names,
        flags: ParseFlags,
    ) -> Result<(), Error> {
        self.started.store(true, std::sync::atomic::Ordering::Relaxed);
        match input.into() {
            ExpressionInput::Parsed(parsed) => self.check_parsed(parsed),
            ExpressionInput::Source(source) => self.parser().lint(source, names, flags),
        }
    }

    /// Implements Symfony `ExpressionLanguage::evaluate()` with the supplied variables.
    pub fn evaluate<'a>(
        &self,
        input: impl Into<ExpressionInput<'a>>,
        variables: &Variables,
    ) -> Result<Value, Error> {
        self.started.store(true, std::sync::atomic::Ordering::Relaxed);
        let parsed;
        let expression = match input.into() {
            ExpressionInput::Source(source) => {
                let names = variables.keys().cloned().collect();
                parsed = self.parse_source(source, &names, ParseFlags::NONE)?;
                &parsed
            }
            ExpressionInput::Parsed(parsed) => {
                self.check_parsed(parsed)?;
                parsed
            }
        };
        crate::eval::evaluate(expression.nodes(), variables, &self.functions, &self.limits)
    }

    fn parser(&self) -> Parser {
        Parser::new(self.limits.clone(), self.function_names.iter().cloned())
    }

    fn parse_source(
        &self,
        source: &str,
        names: &Names,
        flags: ParseFlags,
    ) -> Result<ParsedExpression, Error> {
        if source.len() > self.limits.max_expression_len {
            return Err(Error::limit(
                LimitKind::ExpressionLength,
                self.limits.max_expression_len,
            ));
        }
        if self.limits.max_cache_entries == 0 && self.external.is_none() {
            return self.parser().parse(source, names, flags);
        }

        let mut sorted = names.entries.clone();
        // PHP's mixed numeric/string comparator can be non-transitive. All source
        // identifiers are non-numeric. Use a total order even for arbitrary caller keys.
        if sorted
            .iter()
            .all(|(_, name)| crate::value::numeric_string(name).is_some())
        {
            sorted.sort_by(|(_, a), (_, b)| php_name_order(a, b));
        } else {
            sorted.sort_by(|(_, a), (_, b)| a.cmp(b));
        }
        let key = cache_key(source, &sorted, flags);
        let identity = CacheIdentity {
            names: sorted,
            functions: self.function_names.clone(),
            flags,
        };
        let valid = |parsed: &ParsedExpression| {
            parsed.expression() == source
                && parsed.cache_identity.as_deref() == Some(&identity)
                && self.check_parsed(parsed).is_ok()
        };

        if let Some(parsed) = self.local.get(&key).filter(valid) {
            return Ok(parsed);
        }
        if let Some(parsed) = self
            .external
            .as_ref()
            .and_then(|cache| cache.get(&key))
            .filter(valid)
        {
            self.local.insert(&key, parsed.clone());
            return Ok(parsed);
        }

        let mut parsed = self.parser().parse(source, names, flags)?;
        parsed.cache_identity = Some(Arc::new(identity));
        if let Some(cache) = &self.external {
            cache.insert(&key, parsed.clone());
        }
        self.local.insert(&key, parsed.clone());
        Ok(parsed)
    }

    fn check_parsed(&self, parsed: &ParsedExpression) -> Result<(), Error> {
        for (used, max, kind) in [
            (
                parsed.source.len(),
                self.limits.max_expression_len,
                LimitKind::ExpressionLength,
            ),
            (parsed.token_count, self.limits.max_tokens, LimitKind::Tokens),
            (
                parsed.root.depth.max(parsed.parser_depth),
                self.limits.max_nesting_depth,
                LimitKind::NestingDepth,
            ),
        ] {
            if used > max {
                return Err(Error::limit(kind, max));
            }
        }
        Ok(())
    }
}

fn php_name_order(a: &str, b: &str) -> Ordering {
    match (crate::value::numeric_string(a), crate::value::numeric_string(b)) {
        (Some(a), Some(b)) => a.php_cmp(&b).unwrap_or(Ordering::Equal),
        _ => a.cmp(b),
    }
}

fn cache_key(source: &str, names: &[(Option<String>, String)], flags: ParseFlags) -> String {
    use std::fmt::Write as _;
    let mut raw = format!("{source}//");
    for (i, (runtime_name, source_name)) in names.iter().enumerate() {
        if i > 0 {
            raw.push('|');
        }
        if let Some(runtime_name) = runtime_name {
            raw.push_str(runtime_name);
            raw.push(':');
        }
        raw.push_str(source_name);
    }
    if flags != ParseFlags::NONE {
        let _ = write!(raw, "//{}", flags.bits());
    }
    let mut encoded = String::new();
    for byte in raw.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) {
            encoded.push(char::from(byte));
        } else {
            let _ = write!(encoded, "%{byte:02X}");
        }
    }
    encoded
}

fn extremum(
    name: &str,
    direction: Ordering,
    args: &[Value],
    limits: &Limits,
    budget: &mut usize,
) -> Result<Value, Error> {
    let Some((first, rest)) = args.split_first() else {
        return Err(Error::type_error(format!(
            "{name}() expects at least 1 argument, 0 given"
        )));
    };
    if rest.is_empty() {
        let mut entries = first.entries().ok_or_else(|| {
            Error::type_error(format!(
                "{name}(): Argument #1 ($value) must be of type array, {} given",
                first.type_name()
            ))
        })?;
        let (_, first) = entries.next().ok_or_else(|| Error::InvalidArgument {
            message: format!("{name}(): Argument #1 ($value) must contain at least one element"),
        })?;
        extremum_values(direction, first, entries.map(|(_, value)| value), limits, budget)
    } else {
        extremum_values(direction, first, rest.iter(), limits, budget)
    }
}

fn extremum_values<'a>(
    direction: Ordering,
    mut best: &'a Value,
    others: impl Iterator<Item = &'a Value>,
    limits: &Limits,
    budget: &mut usize,
) -> Result<Value, Error> {
    for value in others {
        charge(budget, 1, limits)?;
        if value.php_cmp(best) == Some(direction) {
            best = value;
        }
    }
    Ok(best.clone())
}

fn count(args: &[Value], limits: &Limits, budget: &mut usize) -> Result<Value, Error> {
    let Some(first) = args.first() else {
        return Err(Error::type_error("count() expects at least 1 argument, 0 given"));
    };
    if args.len() > 2 {
        return Err(Error::type_error(format!(
            "count() expects at most 2 arguments, {} given",
            args.len()
        )));
    }
    let entries = first.entries().ok_or_else(|| {
        Error::type_error(format!(
            "count(): Argument #1 ($value) must be of type Countable|array, {} given",
            first.type_name()
        ))
    })?;
    let recursive = match args.get(1) {
        None | Some(Value::Int(0) | Value::Bool(false) | Value::Null) => false,
        Some(Value::Int(1) | Value::Bool(true)) => true,
        Some(_) => {
            return Err(Error::InvalidArgument {
                message: "count(): Argument #2 ($mode) must be either COUNT_NORMAL or COUNT_RECURSIVE".into(),
            });
        }
    };
    let mut total = entries.len();
    if recursive {
        let mut work = vec![entries];
        while let Some(mut entries) = work.pop() {
            for (_, entry) in entries.by_ref() {
                charge(budget, 1, limits)?;
                if let Some(children) = entry.entries() {
                    total = total.saturating_add(children.len());
                    work.push(children);
                }
            }
        }
    }
    Ok(Value::Int(total as i64))
}
