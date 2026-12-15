use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::sync::Arc;

use crate::operators::charge;
use crate::{Error, LimitKind, Limits};

/// Named runtime values, equivalent to Symfony's `$values` argument.
pub type Variables = BTreeMap<String, Value>;

/// A PHP array key.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
#[non_exhaustive]
pub enum MapKey {
    /// Integer key.
    Int(i64),
    /// String key. Canonical decimal integers are converted during array operations.
    String(String),
}

impl MapKey {
    /// Applies PHP's integer string key conversion.
    pub fn canonical(self) -> Self {
        match self {
            Self::String(text) => canonical_integer(&text).map_or(Self::String(text), Self::Int),
            key => key,
        }
    }

    pub(crate) fn as_ref(&self) -> KeyRef<'_> {
        match self {
            Self::Int(n) => KeyRef::Int(*n),
            Self::String(s) => canonical_integer(s).map_or(KeyRef::String(s), KeyRef::Int),
        }
    }
}

fn canonical_integer(text: &str) -> Option<i64> {
    if text.len() > 20 {
        return None;
    }
    let n: i64 = text.parse().ok()?;
    (text == n.to_string()).then_some(n)
}

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
pub(crate) enum KeyRef<'a> {
    Int(i64),
    String(&'a str),
}

impl From<i64> for MapKey {
    fn from(value: i64) -> Self {
        Self::Int(value)
    }
}

impl From<&str> for MapKey {
    fn from(value: &str) -> Self {
        canonical_integer(value).map_or_else(|| Self::String(value.into()), Self::Int)
    }
}

/// Caller-defined access to the members used by Symfony's `GetAttrNode`.
pub trait ObjectAccessor: fmt::Debug + Send + Sync {
    /// Returns the object type name for diagnostics.
    fn type_name(&self) -> &str;

    /// Reads an exposed property, returning `None` if it is absent.
    fn get_property(&self, name: &str) -> Result<Option<Value>, Error>;

    /// Borrows a property so evaluation can validate it before cloning.
    ///
    /// Return `None` to use the owned accessor or borrow `Value::Null` for a missing property.
    fn get_property_ref(&self, _name: &str) -> Option<&Value> {
        None
    }

    /// Checks for an exposed, non-null property, analogous to PHP `isset`.
    fn has_property(&self, name: &str) -> Result<bool, Error> {
        if let Some(value) = self.get_property_ref(name) {
            return Ok(!matches!(value, Value::Null));
        }
        let value = self.get_property(name)?;
        let present = value.as_ref().is_some_and(|value| !matches!(value, Value::Null));
        if let Some(value) = value {
            drop_value(value);
        }
        Ok(present)
    }

    /// Checks whether a method may be called before evaluating its arguments.
    ///
    /// Accessors that dispatch entirely in `call_method` can use the default and reject names there.
    fn has_method(&self, _name: &str) -> bool {
        true
    }

    /// Invokes an exposed method, receiving the evaluated arguments in source order.
    fn call_method(&self, name: &str, args: &[Value]) -> Result<Value, Error>;
}

type Method = dyn Fn(&[Value]) -> Result<Value, Error> + Send + Sync;

/// Object whose members must be individually registered.
pub struct SimpleObject {
    name: String,
    properties: BTreeMap<String, Value>,
    methods: BTreeMap<String, Box<Method>>,
}

impl SimpleObject {
    /// Starts defining an object with a diagnostic type name.
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            properties: BTreeMap::new(),
            methods: BTreeMap::new(),
        }
    }

    /// Exposes a property for direct reads and null coalescing.
    #[must_use]
    pub fn property(mut self, name: impl Into<String>, value: impl Into<Value>) -> Self {
        if let Some(previous) = self.properties.insert(name.into(), value.into()) {
            drop_value(previous);
        }
        self
    }

    /// Exposes a method by name. PHP method names are ASCII case insensitive.
    #[must_use]
    pub fn method(
        mut self,
        name: impl Into<String>,
        method: impl Fn(&[Value]) -> Result<Value, Error> + Send + Sync + 'static,
    ) -> Self {
        self.methods
            .insert(name.into().to_ascii_lowercase(), Box::new(method));
        self
    }

    /// Builds an object value suitable for the variable table.
    pub fn build(self) -> Value {
        Value::Object(Arc::new(self))
    }
}

impl Drop for SimpleObject {
    fn drop(&mut self) {
        for value in std::mem::take(&mut self.properties).into_values() {
            drop_value(value);
        }
    }
}

impl fmt::Debug for SimpleObject {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SimpleObject")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

impl ObjectAccessor for SimpleObject {
    fn type_name(&self) -> &str {
        &self.name
    }

    fn get_property(&self, name: &str) -> Result<Option<Value>, Error> {
        Ok(self.properties.get(name).cloned())
    }

    fn get_property_ref(&self, name: &str) -> Option<&Value> {
        Some(self.properties.get(name).unwrap_or(&Value::Null))
    }

    fn has_property(&self, name: &str) -> Result<bool, Error> {
        Ok(self
            .properties
            .get(name)
            .is_some_and(|value| !matches!(value, Value::Null)))
    }

    fn has_method(&self, name: &str) -> bool {
        self.methods.contains_key(&name.to_ascii_lowercase())
    }

    fn call_method(&self, name: &str, args: &[Value]) -> Result<Value, Error> {
        let method = self
            .methods
            .get(&name.to_ascii_lowercase())
            .ok_or_else(|| missing_method(name, &self.name))?;
        method(args)
    }
}

pub(crate) fn missing_method(name: &str, class: &str) -> Error {
    Error::runtime(format!("Unable to call method \"{name}\" of object \"{class}\"."))
}

/// A PHP `UnitEnum` or `BackedEnum` case.
#[derive(Clone, Debug)]
pub struct EnumValue {
    class: String,
    name: String,
    backing: Option<MapKey>,
}

impl EnumValue {
    /// Creates a PHP `UnitEnum` case.
    pub fn unit(class: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            class: class.into(),
            name: name.into(),
            backing: None,
        }
    }

    /// Creates a PHP `BackedEnum` case with an integer or string backing value.
    pub fn backed(class: impl Into<String>, name: impl Into<String>, backing: MapKey) -> Self {
        Self {
            class: class.into(),
            name: name.into(),
            backing: Some(backing),
        }
    }

    /// Returns the enum class name.
    pub fn class(&self) -> &str {
        &self.class
    }

    /// Returns the PHP enum `name` property.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Returns the PHP enum `value` property, when backed.
    pub fn value(&self) -> Option<&MapKey> {
        self.backing.as_ref()
    }

    pub(crate) fn property(&self, key: &str) -> Option<Value> {
        match key {
            "name" => Some(Value::String(self.name.clone())),
            "value" => self.backing.as_ref().map(|value| match value {
                MapKey::Int(n) => Value::Int(*n),
                MapKey::String(s) => Value::String(s.clone()),
            }),
            _ => None,
        }
    }
}

impl PartialEq for EnumValue {
    fn eq(&self, other: &Self) -> bool {
        self.class == other.class && self.name == other.name
    }
}

impl Eq for EnumValue {}

/// Values accepted by the Symfony expression evaluator, represented in Rust.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum Value {
    /// PHP `null`.
    Null,
    /// PHP boolean.
    Bool(bool),
    /// PHP integer on a 64-bit platform.
    Int(i64),
    /// PHP double.
    Float(f64),
    /// PHP string represented as UTF-8.
    String(String),
    /// PHP array with sequential integer keys.
    List(Vec<Value>),
    /// PHP array with ordered keys. Use `Value::from` to normalize caller-provided entries.
    Map(Vec<(MapKey, Value)>),
    /// Object accessible only through a caller-supplied accessor.
    Object(Arc<dyn ObjectAccessor>),
    /// PHP enum case.
    Enum(EnumValue),
}

impl Value {
    /// Applies PHP boolean coercion, including the falsy string `"0"`.
    pub fn is_truthy(&self) -> bool {
        match self {
            Self::Null => false,
            Self::Bool(value) => *value,
            Self::Int(value) => *value != 0,
            Self::Float(value) => *value != 0.0,
            Self::String(value) => !value.is_empty() && value != "0",
            Self::List(value) => !value.is_empty(),
            Self::Map(value) => !value.is_empty(),
            Self::Object(_) | Self::Enum(_) => true,
        }
    }

    /// Implements PHP `===`, including array order and object identity.
    pub fn strict_eq(&self, other: &Self) -> bool {
        compare(self, other, true, |_| Ok(()))
            .unwrap_or_else(|_| unreachable!("unmetered comparison cannot fail"))
            == Some(Ordering::Equal)
    }

    fn strict_scalar_eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Null, Self::Null) => true,
            (Self::Bool(a), Self::Bool(b)) => a == b,
            (Self::Int(a), Self::Int(b)) => a == b,
            (Self::Float(a), Self::Float(b)) => a == b,
            (Self::String(a), Self::String(b)) => a == b,
            (Self::Object(a), Self::Object(b)) => Arc::ptr_eq(a, b),
            (Self::Enum(a), Self::Enum(b)) => a == b,
            _ => false,
        }
    }

    /// Implements PHP 8 `==`. Objects use their exposed Rust identity.
    pub fn loose_eq(&self, other: &Self) -> bool {
        self.php_cmp(other) == Some(Ordering::Equal)
    }

    /// Applies PHP 8 ordering, returning `None` for unordered values.
    pub fn php_cmp(&self, other: &Self) -> Option<Ordering> {
        compare(self, other, false, |_| Ok(()))
            .unwrap_or_else(|_| unreachable!("unmetered comparison cannot fail"))
    }

    fn scalar_cmp(&self, other: &Self) -> Option<Ordering> {
        use Value::{Bool, Enum, Float, Int, List, Map, Null, Object, String};
        Some(match (self, other) {
            (Bool(_), _) | (_, Bool(_)) => self.is_truthy().cmp(&other.is_truthy()),
            (Null, String(value)) => "".cmp(value),
            (String(value), Null) => value.as_str().cmp(""),
            (Null, _) | (_, Null) => self.is_truthy().cmp(&other.is_truthy()),
            (Int(a), Int(b)) => a.cmp(b),
            (Float(a), Float(b)) => a.partial_cmp(b)?,
            (Int(a), Float(b)) => (*a as f64).partial_cmp(b)?,
            (Float(a), Int(b)) => a.partial_cmp(&(*b as f64))?,
            (String(a), String(b)) => match (numeric_string(a), numeric_string(b)) {
                (Some(a), Some(b)) => number_cmp(&a, &b)?,
                _ => a.cmp(b),
            },
            (Float(a), String(_)) if a.is_nan() => return None,
            (Int(_) | Float(_), String(_)) => number_string_cmp(self, other)?,
            (String(_), Int(_) | Float(_)) => number_string_cmp(other, self)?.reverse(),
            (Object(_) | Enum(_), Object(_) | Enum(_)) => {
                return self.strict_scalar_eq(other).then_some(Ordering::Equal);
            }
            (Object(_) | Enum(_), _) => Ordering::Greater,
            (_, Object(_) | Enum(_)) => Ordering::Less,
            (List(_) | Map(_), _) => Ordering::Greater,
            (_, List(_) | Map(_)) => Ordering::Less,
        })
    }

    pub(crate) fn entries(&self) -> Option<Entries<'_>> {
        match self {
            Self::List(values) => Some(Entries::List(values.iter().enumerate())),
            Self::Map(values) => Some(Entries::Map(values.iter())),
            _ => None,
        }
    }

    pub(crate) fn to_php_string(&self) -> Result<Cow<'_, str>, Error> {
        Ok(match self {
            Self::Null | Self::Bool(false) => Cow::Borrowed(""),
            Self::Bool(true) => Cow::Borrowed("1"),
            Self::Int(value) => Cow::Owned(value.to_string()),
            Self::Float(value) => Cow::Owned(float_text(*value, false)),
            Self::String(value) => Cow::Borrowed(value),
            Self::List(_) | Self::Map(_) => Cow::Borrowed("Array"),
            Self::Object(value) => {
                return Err(Error::type_error(format!(
                    "Object of class {} could not be converted to string",
                    value.type_name()
                )));
            }
            Self::Enum(value) => {
                return Err(Error::type_error(format!(
                    "Object of class {} could not be converted to string",
                    value.class()
                )));
            }
        })
    }

    pub(crate) fn to_array_key(&self) -> Result<MapKey, Error> {
        Ok(match self {
            Self::Int(n) => MapKey::Int(*n),
            Self::Float(n) => MapKey::Int(float_to_int(*n)),
            Self::Bool(b) => MapKey::Int(i64::from(*b)),
            Self::Null => MapKey::String(String::new()),
            Self::String(s) => MapKey::from(s.as_str()),
            _ => return Err(Error::type_error("Illegal offset type")),
        })
    }

    pub(crate) fn type_name(&self) -> &str {
        match self {
            Self::Null => "null",
            Self::Bool(_) => "bool",
            Self::Int(_) => "int",
            Self::Float(_) => "float",
            Self::String(_) => "string",
            Self::List(_) | Self::Map(_) => "array",
            Self::Object(object) => object.type_name(),
            Self::Enum(case) => case.class(),
        }
    }
}

impl PartialEq for Value {
    fn eq(&self, other: &Self) -> bool {
        self.strict_eq(other)
    }
}

pub(crate) fn numeric_string(text: &str) -> Option<Value> {
    let text = text.trim_matches(|c: char| c.is_ascii_whitespace() || c == '\x0b');
    if let Ok(value) = text.parse::<i64>() {
        return Some(Value::Int(value));
    }
    if !text.bytes().all(|b| b.is_ascii_digit() || b".+-eE".contains(&b)) {
        return None;
    }
    text.parse::<f64>().ok().map(Value::Float)
}

pub(crate) fn float_to_int(value: f64) -> i64 {
    if !value.is_finite() {
        return 0;
    }
    if (-9_223_372_036_854_775_808.0..9_223_372_036_854_775_808.0).contains(&value) {
        return value as i64;
    }
    // PHP discards all but the low 64 bits of a finite value.
    let low = value.abs() % 18_446_744_073_709_551_616.0;
    let low = low as u64 as i64;
    if value.is_sign_negative() {
        low.wrapping_neg()
    } else {
        low
    }
}

pub(crate) fn float_text(value: f64, literal: bool) -> String {
    if value.is_nan() {
        return "NAN".into();
    }
    if value.is_infinite() {
        return if value.is_sign_negative() { "-INF" } else { "INF" }.into();
    }

    // PHP string conversion uses 14 significant digits. var_export uses the shortest round-trip.
    let scientific = if literal {
        format!("{value:e}")
    } else {
        format!("{value:.13e}")
    };
    let (mantissa, exponent) = scientific.split_once('e').unwrap_or((&scientific, "0"));
    let exponent: i32 = exponent.parse().unwrap_or_default();
    if !(-4..if literal { 17 } else { 14 }).contains(&exponent) {
        let mantissa = mantissa.trim_end_matches('0').trim_end_matches('.');
        let mantissa = if mantissa.contains('.') {
            mantissa.into()
        } else {
            format!("{mantissa}.0")
        };
        return format!("{mantissa}E{exponent:+}");
    }
    let text = if literal {
        value.to_string()
    } else {
        let places = (13 - exponent).max(0) as usize;
        let rounded = format!("{value:.places$}");
        if rounded.contains('.') {
            rounded.trim_end_matches('0').trim_end_matches('.').into()
        } else {
            rounded
        }
    };
    if literal && !text.contains('.') {
        format!("{text}.0")
    } else {
        text
    }
}

pub(crate) enum Entries<'a> {
    List(std::iter::Enumerate<std::slice::Iter<'a, Value>>),
    Map(std::slice::Iter<'a, (MapKey, Value)>),
}

impl<'a> Iterator for Entries<'a> {
    type Item = (KeyRef<'a>, &'a Value);

    fn next(&mut self) -> Option<Self::Item> {
        match self {
            Self::List(iter) => iter.next().map(|(key, value)| (KeyRef::Int(key as i64), value)),
            Self::Map(iter) => iter.next().map(|(key, value)| (key.as_ref(), value)),
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        match self {
            Self::List(iter) => iter.size_hint(),
            Self::Map(iter) => iter.size_hint(),
        }
    }
}

impl ExactSizeIterator for Entries<'_> {}

macro_rules! from_value {
    ($variant:ident, $($type:ty),+) => {
        $(impl From<$type> for Value {
            fn from(value: $type) -> Self {
                Self::$variant(value.into())
            }
        })+
    };
}

from_value!(Bool, bool);
from_value!(Int, i8, u8, i16, u16, i32, u32, i64);
from_value!(Float, f32, f64);
from_value!(String, String, &str);
from_value!(List, Vec<Value>);
from_value!(Enum, EnumValue);

impl From<Arc<dyn ObjectAccessor>> for Value {
    fn from(value: Arc<dyn ObjectAccessor>) -> Self {
        Self::Object(value)
    }
}

impl From<Vec<(MapKey, Value)>> for Value {
    fn from(values: Vec<(MapKey, Value)>) -> Self {
        let mut map = OrderedMap::default();
        for (key, value) in values {
            map.insert(key.canonical(), value);
        }
        Self::Map(map.into_entries())
    }
}

#[derive(Default)]
pub(crate) struct OrderedMap {
    entries: Vec<(MapKey, Value)>,
    positions: HashMap<MapKey, usize>,
}

impl OrderedMap {
    pub(crate) fn insert(&mut self, key: MapKey, value: Value) {
        use std::collections::hash_map::Entry;
        match self.positions.entry(key) {
            Entry::Occupied(entry) => self.entries[*entry.get()].1 = value,
            Entry::Vacant(entry) => {
                self.entries.push((entry.key().clone(), value));
                entry.insert(self.entries.len() - 1);
            }
        }
    }

    pub(crate) fn into_entries(self) -> Vec<(MapKey, Value)> {
        self.entries
    }
}

impl OrderedMap {
    pub(crate) fn insert_if_absent(&mut self, key: MapKey, value: &Value, max: usize) -> Result<(), Error> {
        use std::collections::hash_map::Entry;
        if let Entry::Vacant(entry) = self.positions.entry(key) {
            if self.entries.len() >= max {
                return Err(Error::limit(crate::LimitKind::CollectionLength, max));
            }
            self.entries.push((entry.key().clone(), value.clone()));
            entry.insert(self.entries.len() - 1);
        }
        Ok(())
    }

    pub(crate) fn into_value(self) -> Value {
        if self
            .entries
            .iter()
            .enumerate()
            .all(|(i, (key, _))| *key == MapKey::Int(i as i64))
        {
            Value::List(self.entries.into_iter().map(|(_, value)| value).collect())
        } else {
            Value::Map(self.entries)
        }
    }
}

pub(crate) fn drop_value(value: Value) {
    let mut work = Vec::new();
    let mut value = value;
    loop {
        match value {
            Value::List(values) => work.extend(values),
            Value::Map(values) => work.extend(values.into_iter().map(|(_, value)| value)),
            _ => {}
        }
        let Some(next) = work.pop() else { break };
        value = next;
    }
}

pub(crate) fn check_value(value: &Value, limits: &Limits, budget: &mut usize) -> Result<(), Error> {
    // Value's public vectors and derived Clone use Rust's stack. Bound their depth even when
    // callers configure the heap-backed parser to accept deeper expressions.
    let max_depth = limits.max_nesting_depth.min(256);
    let mut work = vec![(value, 1)];
    while let Some((value, depth)) = work.pop() {
        if depth > max_depth {
            return Err(Error::limit(LimitKind::NestingDepth, max_depth));
        }
        match value {
            Value::List(items) => {
                if items.len() > limits.max_collection_len {
                    return Err(Error::limit(
                        LimitKind::CollectionLength,
                        limits.max_collection_len,
                    ));
                }
                charge(budget, items.len(), limits)?;
                work.extend(items.iter().map(|item| (item, depth + 1)));
            }
            Value::Map(items) => {
                if items.len() > limits.max_collection_len {
                    return Err(Error::limit(
                        LimitKind::CollectionLength,
                        limits.max_collection_len,
                    ));
                }
                charge(budget, items.len(), limits)?;
                for (key, item) in items {
                    if let crate::MapKey::String(key) = key {
                        check_string(key.len(), limits, budget)?;
                    }
                    work.push((item, depth + 1));
                }
            }
            Value::String(text) => check_string(text.len(), limits, budget)?,
            Value::Enum(case) => {
                check_string(case.class().len(), limits, budget)?;
                check_string(case.name().len(), limits, budget)?;
                if let Some(crate::MapKey::String(text)) = case.value() {
                    check_string(text.len(), limits, budget)?;
                }
            }
            _ => {}
        }
    }
    Ok(())
}

fn check_string(len: usize, limits: &Limits, budget: &mut usize) -> Result<(), Error> {
    if len > limits.max_string_len {
        return Err(Error::limit(LimitKind::StringLength, limits.max_string_len));
    }
    // Meter bulk string work as well as AST visits. Repeated reads of one large string
    // can otherwise produce a collection with thousands of owned copies.
    charge(budget, len / 4096, limits)
}

fn number_cmp(a: &Value, b: &Value) -> Option<Ordering> {
    match (a, b) {
        (Value::Int(a), Value::Int(b)) => Some(a.cmp(b)),
        (Value::Float(a), Value::Float(b)) => a.partial_cmp(b),
        (Value::Int(a), Value::Float(b)) => (*a as f64).partial_cmp(b),
        (Value::Float(a), Value::Int(b)) => a.partial_cmp(&(*b as f64)),
        _ => unreachable!("numeric operands"),
    }
}

fn number_string_cmp(number: &Value, string: &Value) -> Option<Ordering> {
    let Value::String(text) = string else {
        unreachable!("string operand")
    };
    if matches!(number, Value::Float(n) if n.is_nan()) {
        return None;
    }
    match numeric_string(text) {
        Some(parsed) => number_cmp(number, &parsed),
        None => Some(number.to_php_string().ok()?.as_ref().cmp(text)),
    }
}

pub(crate) fn strict_eq_budgeted(
    a: &Value,
    b: &Value,
    limits: &Limits,
    budget: &mut usize,
) -> Result<bool, Error> {
    Ok(compare(a, b, true, |steps| charge(budget, steps, limits))? == Some(Ordering::Equal))
}

pub(crate) fn php_cmp_budgeted(
    a: &Value,
    b: &Value,
    limits: &Limits,
    budget: &mut usize,
) -> Result<Option<Ordering>, Error> {
    compare(a, b, false, |steps| charge(budget, steps, limits))
}

enum Comparison<'a> {
    Pair(&'a Value, &'a Value),
    Ordered(Entries<'a>, Entries<'a>),
    Indexed(Entries<'a>, HashMap<KeyRef<'a>, &'a Value>),
}

fn compare(
    a: &Value,
    b: &Value,
    strict: bool,
    mut meter: impl FnMut(usize) -> Result<(), Error>,
) -> Result<Option<Ordering>, Error> {
    let mut work = vec![Comparison::Pair(a, b)];
    while let Some(task) = work.pop() {
        match task {
            Comparison::Pair(a, b) => {
                meter(1)?;
                if let (Some(left), Some(right)) = (a.entries(), b.entries()) {
                    if left.len() != right.len() {
                        return Ok(Some(left.len().cmp(&right.len())));
                    }
                    if strict {
                        work.push(Comparison::Ordered(left, right));
                    } else {
                        let mut index = HashMap::new();
                        for (key, value) in right {
                            meter(1)?;
                            meter_key(key, &mut meter)?;
                            index.insert(key, value);
                        }
                        work.push(Comparison::Indexed(left, index));
                    }
                } else {
                    meter_scalars(a, b, strict, &mut meter)?;
                    let ordering = if strict {
                        a.strict_scalar_eq(b).then_some(Ordering::Equal)
                    } else {
                        a.scalar_cmp(b)
                    };
                    if ordering != Some(Ordering::Equal) {
                        return Ok(ordering);
                    }
                }
            }
            Comparison::Ordered(mut left, mut right) => {
                if let Some(((ka, a), (kb, b))) = left.next().zip(right.next()) {
                    meter(2)?;
                    meter_key(ka, &mut meter)?;
                    meter_key(kb, &mut meter)?;
                    if ka != kb {
                        return Ok(None);
                    }
                    work.push(Comparison::Ordered(left, right));
                    work.push(Comparison::Pair(a, b));
                }
            }
            Comparison::Indexed(mut left, index) => {
                if let Some((key, a)) = left.next() {
                    meter(2)?;
                    meter_key(key, &mut meter)?;
                    let Some(&b) = index.get(&key) else {
                        return Ok(None);
                    };
                    work.push(Comparison::Indexed(left, index));
                    work.push(Comparison::Pair(a, b));
                }
            }
        }
    }
    Ok(Some(Ordering::Equal))
}

fn meter_key(key: KeyRef<'_>, meter: &mut impl FnMut(usize) -> Result<(), Error>) -> Result<(), Error> {
    if let KeyRef::String(s) = key {
        meter(s.len() / 4096)?;
    }
    Ok(())
}

fn meter_scalars(
    a: &Value,
    b: &Value,
    strict: bool,
    meter: &mut impl FnMut(usize) -> Result<(), Error>,
) -> Result<(), Error> {
    use Value::{Enum, Float, Int, String};
    match (a, b) {
        (String(a), String(b)) => {
            meter(a.len().min(b.len()) / 4096)?;
            if !strict {
                meter(1 + a.len() / 4096)?;
                meter(1 + b.len() / 4096)?;
            }
        }
        (String(s), Int(_) | Float(_)) | (Int(_) | Float(_), String(s)) if !strict => {
            meter(1 + s.len() / 4096)?;
        }
        (Enum(a), Enum(b)) => {
            meter(a.class.len().min(b.class.len()) / 4096)?;
            meter(a.name.len().min(b.name.len()) / 4096)?;
        }
        _ => {}
    }
    Ok(())
}
