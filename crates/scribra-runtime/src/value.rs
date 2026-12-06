//! The native value model.
//!
//! [`Value`] is a small enum (16 bytes of payload plus tag) whose heap
//! variants are reference counted. Arrays and objects have **reference
//! semantics**, as in the reference engine: `b = a; b[0] = 5` mutates the
//! array seen through `a`. They are therefore shared through an `Arc` with a
//! single `RwLock` per collection, which keeps every value `Send + Sync` so
//! host data can be shared across threads and renders.
//!
//! The lock is an implementation detail behind [`Array`] and [`Object`]:
//! callers never hold a guard while user code runs, so evaluation cannot
//! deadlock on a collection.

use std::fmt;
use std::sync::{Arc, RwLock, RwLockReadGuard, RwLockWriteGuard};

use indexmap::IndexMap;
use num_bigint::BigInt;
use rust_decimal::Decimal;

use crate::function::Function;
use crate::time::{DateTime, TimeSpan};

/// A runtime value.
#[derive(Clone, Default)]
pub enum Value {
    /// `null`.
    #[default]
    Null,
    /// The special `empty` object: equal to any empty value.
    Empty,
    /// `true` / `false`.
    Bool(bool),
    /// A 64-bit integer. The reference engine distinguishes `int` (32-bit)
    /// from `long`; every arithmetic result is "fitted" to the smallest of
    /// the two, so a single variant reports `int` or `long` from its range.
    Int(i64),
    /// An arbitrary precision integer (`bigint`), only for values that do
    /// not fit in an `i64`.
    BigInt(Arc<BigInt>),
    /// A `double`.
    Double(f64),
    /// A `float` (single precision, `1.5f`).
    Float(f32),
    /// A `decimal` (`1.5m`).
    Decimal(Decimal),
    /// An immutable string.
    String(Arc<str>),
    /// An array (reference semantics).
    Array(Array),
    /// An object (reference semantics).
    Object(Object),
    /// A lazy integer range (`1..10`).
    Range(Range),
    /// A function (user-defined, builtin or host).
    Function(Function),
    /// A date and time (no time zone, like .NET `DateTime` with an
    /// unspecified kind).
    DateTime(DateTime),
    /// A duration (.NET `TimeSpan`, 100 ns ticks).
    TimeSpan(TimeSpan),
}

impl Value {
    /// Creates a string value.
    pub fn string(s: impl Into<Arc<str>>) -> Value {
        Value::String(s.into())
    }

    /// Creates an integer value from a big integer, demoting it to
    /// [`Value::Int`] when it fits.
    pub fn from_bigint(value: BigInt) -> Value {
        match i64::try_from(&value) {
            Ok(v) => Value::Int(v),
            Err(_) => Value::BigInt(Arc::new(value)),
        }
    }

    /// Returns `true` for `null`.
    pub fn is_null(&self) -> bool {
        matches!(self, Value::Null)
    }

    /// Returns `true` for `null` and `empty`.
    pub fn is_null_or_empty_object(&self) -> bool {
        matches!(self, Value::Null | Value::Empty)
    }

    /// Returns `true` for all numeric variants.
    pub fn is_number(&self) -> bool {
        matches!(self, Value::Int(_) | Value::BigInt(_) | Value::Double(_) | Value::Float(_) | Value::Decimal(_))
    }

    /// Returns `true` for integer variants.
    pub fn is_integer(&self) -> bool {
        matches!(self, Value::Int(_) | Value::BigInt(_))
    }

    /// Returns the string slice of a string value.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::String(s) => Some(s),
            _ => None,
        }
    }

    /// Returns the array of an array value.
    pub fn as_array(&self) -> Option<&Array> {
        match self {
            Value::Array(a) => Some(a),
            _ => None,
        }
    }

    /// Returns the object of an object value.
    pub fn as_object(&self) -> Option<&Object> {
        match self {
            Value::Object(o) => Some(o),
            _ => None,
        }
    }

    /// Returns the function of a function value.
    pub fn as_function(&self) -> Option<&Function> {
        match self {
            Value::Function(f) => Some(f),
            _ => None,
        }
    }

    /// Returns `true` when the value can be enumerated as a list (array or
    /// range).
    pub fn is_list(&self) -> bool {
        matches!(self, Value::Array(_) | Value::Range(_))
    }

    /// The script type name, as reported in diagnostics and by
    /// `object.typeof`-like helpers (`int`, `long`, `string`, `array`, ...).
    pub fn type_name(&self) -> &'static str {
        match self {
            Value::Null => "null",
            Value::Empty => "object",
            Value::Bool(_) => "bool",
            Value::Int(v) => {
                if i32::try_from(*v).is_ok() {
                    "int"
                } else {
                    "long"
                }
            }
            Value::BigInt(_) => "bigint",
            Value::Double(_) => "double",
            Value::Float(_) => "float",
            Value::Decimal(_) => "decimal",
            Value::String(_) => "string",
            Value::Array(a) => {
                if a.is_iterator() {
                    "range"
                } else {
                    "array"
                }
            }
            Value::Object(_) => "object",
            Value::Range(_) => "range",
            Value::Function(_) => "function",
            Value::DateTime(_) => "DateTime",
            Value::TimeSpan(_) => "TimeSpan",
        }
    }

    /// Identity comparison for reference values, value comparison otherwise.
    pub fn same_reference(&self, other: &Value) -> bool {
        match (self, other) {
            (Value::Array(a), Value::Array(b)) => a.ptr_eq(b),
            (Value::Object(a), Value::Object(b)) => a.ptr_eq(b),
            (Value::Function(a), Value::Function(b)) => a.ptr_eq(b),
            _ => false,
        }
    }

    /// Freezes the value recursively: arrays and objects become read-only.
    /// Used for host input data shared between renders.
    pub fn freeze(&self) {
        let mut stack = vec![self.clone()];
        let mut guard = 0usize;
        while let Some(v) = stack.pop() {
            guard += 1;
            if guard > 10_000_000 {
                break;
            }
            match v {
                Value::Array(a) => {
                    if a.is_readonly() {
                        continue;
                    }
                    a.set_readonly(true);
                    stack.extend(a.to_vec());
                }
                Value::Object(o) => {
                    if o.is_readonly() {
                        continue;
                    }
                    o.set_readonly(true);
                    stack.extend(o.values());
                }
                _ => {}
            }
        }
    }
}

impl fmt::Debug for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Value::Null => f.write_str("null"),
            Value::Empty => f.write_str("empty"),
            Value::Bool(b) => write!(f, "{b}"),
            Value::Int(i) => write!(f, "{i}"),
            Value::BigInt(i) => write!(f, "{i}n"),
            Value::Double(d) => write!(f, "{d:?}"),
            Value::Float(d) => write!(f, "{d:?}f"),
            Value::Decimal(d) => write!(f, "{d}m"),
            Value::String(s) => write!(f, "{s:?}"),
            Value::Array(a) => write!(f, "Array(len={})", a.len()),
            Value::Object(o) => write!(f, "Object(len={})", o.len()),
            Value::Range(r) => write!(f, "Range({})", r.describe()),
            Value::Function(func) => write!(f, "Function({})", func.name()),
            Value::DateTime(d) => write!(f, "DateTime({d:?})"),
            Value::TimeSpan(t) => write!(f, "TimeSpan({})", t.ticks),
        }
    }
}

macro_rules! impl_from_int {
    ($($t:ty),*) => {$(
        impl From<$t> for Value {
            fn from(v: $t) -> Self {
                Value::Int(i64::from(v))
            }
        }
    )*};
}
impl_from_int!(i8, i16, i32, i64, u8, u16, u32);

impl From<u64> for Value {
    fn from(v: u64) -> Self {
        match i64::try_from(v) {
            Ok(v) => Value::Int(v),
            Err(_) => Value::BigInt(Arc::new(BigInt::from(v))),
        }
    }
}

impl From<usize> for Value {
    fn from(v: usize) -> Self {
        Value::from(v as u64)
    }
}

impl From<i128> for Value {
    fn from(v: i128) -> Self {
        Value::from_bigint(BigInt::from(v))
    }
}

impl From<BigInt> for Value {
    fn from(v: BigInt) -> Self {
        Value::from_bigint(v)
    }
}

impl From<f64> for Value {
    fn from(v: f64) -> Self {
        Value::Double(v)
    }
}

impl From<f32> for Value {
    fn from(v: f32) -> Self {
        Value::Float(v)
    }
}

impl From<Decimal> for Value {
    fn from(v: Decimal) -> Self {
        Value::Decimal(v)
    }
}

impl From<bool> for Value {
    fn from(v: bool) -> Self {
        Value::Bool(v)
    }
}

impl From<&str> for Value {
    fn from(v: &str) -> Self {
        Value::String(v.into())
    }
}

impl From<String> for Value {
    fn from(v: String) -> Self {
        Value::String(v.into())
    }
}

impl From<Arc<str>> for Value {
    fn from(v: Arc<str>) -> Self {
        Value::String(v)
    }
}

impl From<Array> for Value {
    fn from(v: Array) -> Self {
        Value::Array(v)
    }
}

impl From<Object> for Value {
    fn from(v: Object) -> Self {
        Value::Object(v)
    }
}

impl From<Function> for Value {
    fn from(v: Function) -> Self {
        Value::Function(v)
    }
}

impl From<DateTime> for Value {
    fn from(v: DateTime) -> Self {
        Value::DateTime(v)
    }
}

impl From<TimeSpan> for Value {
    fn from(v: TimeSpan) -> Self {
        Value::TimeSpan(v)
    }
}

impl<T: Into<Value>> From<Option<T>> for Value {
    fn from(v: Option<T>) -> Self {
        v.map_or(Value::Null, Into::into)
    }
}

impl<T: Into<Value>> From<Vec<T>> for Value {
    fn from(v: Vec<T>) -> Self {
        Value::Array(Array::from_vec(v.into_iter().map(Into::into).collect()))
    }
}

impl<T: Into<Value>> FromIterator<T> for Value {
    fn from_iter<I: IntoIterator<Item = T>>(iter: I) -> Self {
        Value::Array(Array::from_vec(iter.into_iter().map(Into::into).collect()))
    }
}

fn read<T>(lock: &RwLock<T>) -> RwLockReadGuard<'_, T> {
    lock.read().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn write<T>(lock: &RwLock<T>) -> RwLockWriteGuard<'_, T> {
    lock.write().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Error returned when mutating a read-only collection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReadOnlyError;

#[derive(Default)]
pub(crate) struct ArrayData {
    items: Vec<Value>,
    readonly: bool,
    /// Produced by a lazy sequence of the reference engine (`ScriptRange`):
    /// typed `range` / `iterator` instead of `array`.
    iterator: bool,
    /// Extra named members (`arr.foo = 1`), rarely used.
    members: Option<IndexMap<Arc<str>, Value>>,
    /// Bumped by every change to `items`, like a .NET `List<T>` version:
    /// a `for` loop that enumerates the array directly fails when it moves.
    version: u64,
}

/// A shared, growable array of values.
#[derive(Clone, Default)]
pub struct Array(Arc<RwLock<ArrayData>>);

impl fmt::Debug for Array {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.to_vec()).finish()
    }
}

impl Array {
    /// Creates an empty array.
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates an array from values.
    pub fn from_vec(items: Vec<Value>) -> Self {
        Array(Arc::new(RwLock::new(ArrayData { items, readonly: false, iterator: false, members: None, version: 0 })))
    }

    /// Creates an array standing for a lazy sequence of the reference
    /// engine (results of `array.filter`, `array.limit`, ...).
    pub fn new_iterator(items: Vec<Value>) -> Self {
        let array = Self::from_vec(items);
        write(&array.0).iterator = true;
        array
    }

    /// Whether this array stands for a lazy sequence.
    pub fn is_iterator(&self) -> bool {
        read(&self.0).iterator
    }

    /// Creates an empty array with capacity.
    pub fn with_capacity(capacity: usize) -> Self {
        Self::from_vec(Vec::with_capacity(capacity))
    }

    /// Number of items.
    pub fn len(&self) -> usize {
        read(&self.0).items.len()
    }

    /// `true` when there are no items.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Returns the item at `index`.
    pub fn get(&self, index: usize) -> Option<Value> {
        read(&self.0).items.get(index).cloned()
    }

    /// Sets the item at `index`, growing the array with `null`s if needed
    /// (like the reference `ScriptArray` indexer).
    pub fn set(&self, index: usize, value: Value) -> Result<(), ReadOnlyError> {
        let mut data = write(&self.0);
        if data.readonly {
            return Err(ReadOnlyError);
        }
        if index >= data.items.len() {
            data.items.resize(index + 1, Value::Null);
        }
        data.items[index] = value;
        data.version += 1;
        Ok(())
    }

    /// Appends a value.
    pub fn push(&self, value: Value) -> Result<(), ReadOnlyError> {
        let mut data = write(&self.0);
        if data.readonly {
            return Err(ReadOnlyError);
        }
        data.items.push(value);
        data.version += 1;
        Ok(())
    }

    /// Inserts a value at `index` (clamped to the length).
    pub fn insert(&self, index: usize, value: Value) -> Result<(), ReadOnlyError> {
        let mut data = write(&self.0);
        if data.readonly {
            return Err(ReadOnlyError);
        }
        let index = index.min(data.items.len());
        data.items.insert(index, value);
        data.version += 1;
        Ok(())
    }

    /// Removes the value at `index`.
    pub fn remove(&self, index: usize) -> Result<Option<Value>, ReadOnlyError> {
        let mut data = write(&self.0);
        if data.readonly {
            return Err(ReadOnlyError);
        }
        if index < data.items.len() {
            data.version += 1;
            Ok(Some(data.items.remove(index)))
        } else {
            Ok(None)
        }
    }

    /// Removes every item.
    pub fn clear(&self) -> Result<(), ReadOnlyError> {
        let mut data = write(&self.0);
        if data.readonly {
            return Err(ReadOnlyError);
        }
        data.items.clear();
        data.version += 1;
        Ok(())
    }

    /// Clears the array even when read-only, dropping member values. Used to
    /// break reference cycles at the end of a render.
    pub(crate) fn force_clear(&self) {
        let mut data = write(&self.0);
        data.items = Vec::new();
        data.members = None;
        data.version += 1;
    }

    /// A snapshot of the items (cheap: values are reference counted).
    pub fn to_vec(&self) -> Vec<Value> {
        read(&self.0).items.clone()
    }

    /// Copies the items in `range` (clamped to the current length).
    pub fn to_vec_range(&self, range: std::ops::Range<usize>) -> Vec<Value> {
        let data = read(&self.0);
        let end = range.end.min(data.items.len());
        let start = range.start.min(end);
        data.items[start..end].to_vec()
    }

    /// Modification counter of the items (see [`Object::version`]).
    pub fn version(&self) -> u64 {
        read(&self.0).version
    }

    /// Runs `f` with a borrowed view of the items. `f` must not call back
    /// into the script engine.
    pub fn with_items<R>(&self, f: impl FnOnce(&[Value]) -> R) -> R {
        f(&read(&self.0).items)
    }

    /// Whether the array is read-only.
    pub fn is_readonly(&self) -> bool {
        read(&self.0).readonly
    }

    /// Makes the array read-only (or writable).
    pub fn set_readonly(&self, readonly: bool) {
        write(&self.0).readonly = readonly;
    }

    /// Reference identity.
    pub fn ptr_eq(&self, other: &Array) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    /// A stable identity for cycle detection.
    pub fn id(&self) -> usize {
        Arc::as_ptr(&self.0) as *const () as usize
    }

    /// A shallow copy (new array, same item references).
    pub fn shallow_clone(&self) -> Array {
        let data = read(&self.0);
        Array(Arc::new(RwLock::new(ArrayData {
            items: data.items.clone(),
            readonly: false,
            iterator: false,
            members: data.members.clone(),
            version: 0,
        })))
    }

    /// Gets an extra named member.
    pub fn get_member(&self, name: &str) -> Option<Value> {
        read(&self.0).members.as_ref().and_then(|m| m.get(name).cloned())
    }

    /// Sets an extra named member.
    pub fn set_member(&self, name: &str, value: Value) -> Result<(), ReadOnlyError> {
        let mut data = write(&self.0);
        if data.readonly {
            return Err(ReadOnlyError);
        }
        data.members.get_or_insert_with(IndexMap::new).insert(name.into(), value);
        Ok(())
    }

    /// Names of the extra members.
    pub fn member_names(&self) -> Vec<Arc<str>> {
        read(&self.0).members.as_ref().map(|m| m.keys().cloned().collect()).unwrap_or_default()
    }

    pub(crate) fn weak(&self) -> WeakCollection {
        WeakCollection::Array(Arc::downgrade(&self.0))
    }
}

/// One object member.
#[derive(Clone, Debug)]
struct Slot {
    value: Value,
    readonly: bool,
}

#[derive(Default)]
pub(crate) struct ObjectData {
    map: IndexMap<Arc<str>, Slot>,
    readonly: bool,
    /// Bumped when a member is added or removed (not when a value is
    /// replaced), like a .NET `Dictionary` version.
    version: u64,
}

/// A shared, insertion-ordered map from names to values (the reference
/// engine's `ScriptObject`).
#[derive(Clone, Default)]
pub struct Object(Arc<RwLock<ObjectData>>);

impl fmt::Debug for Object {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_map().entries(self.entries()).finish()
    }
}

impl Object {
    /// Creates an empty object.
    pub fn new() -> Self {
        Self::default()
    }

    /// Number of members.
    pub fn len(&self) -> usize {
        read(&self.0).map.len()
    }

    /// `true` without members.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Whether a member exists.
    pub fn contains_key(&self, key: &str) -> bool {
        read(&self.0).map.contains_key(key)
    }

    /// Gets a member.
    pub fn get(&self, key: &str) -> Option<Value> {
        read(&self.0).map.get(key).map(|s| s.value.clone())
    }

    /// Whether `key` can be written (the object and the member are not
    /// read-only).
    pub fn can_write(&self, key: &str) -> bool {
        let data = read(&self.0);
        !data.readonly && data.map.get(key).is_none_or(|s| !s.readonly)
    }

    /// Sets a member. Fails when the object or the member is read-only.
    pub fn set(&self, key: impl Into<Arc<str>>, value: Value) -> Result<(), ReadOnlyError> {
        self.set_with(key, value, false)
    }

    /// Sets a member and its read-only flag.
    pub fn set_with(&self, key: impl Into<Arc<str>>, value: Value, readonly: bool) -> Result<(), ReadOnlyError> {
        let key = key.into();
        let mut data = write(&self.0);
        if data.readonly {
            return Err(ReadOnlyError);
        }
        match data.map.get_mut(&key) {
            Some(slot) if slot.readonly => Err(ReadOnlyError),
            Some(slot) => {
                slot.value = value;
                slot.readonly = readonly;
                Ok(())
            }
            None => {
                data.map.insert(key, Slot { value, readonly });
                data.version += 1;
                Ok(())
            }
        }
    }

    /// Inserts a member, ignoring read-only flags (host setup).
    pub fn insert(&self, key: impl Into<Arc<str>>, value: impl Into<Value>) {
        let mut data = write(&self.0);
        if data.map.insert(key.into(), Slot { value: value.into(), readonly: false }).is_none() {
            data.version += 1;
        }
    }

    /// Removes a member. Returns the removed value.
    pub fn remove(&self, key: &str) -> Result<Option<Value>, ReadOnlyError> {
        let mut data = write(&self.0);
        if data.readonly {
            return Err(ReadOnlyError);
        }
        let removed = data.map.shift_remove(key).map(|s| s.value);
        if removed.is_some() {
            data.version += 1;
        }
        Ok(removed)
    }

    /// Changes the read-only flag of one member (`readonly x`).
    pub fn set_member_readonly(&self, key: &str, readonly: bool) {
        let mut data = write(&self.0);
        if let Some(slot) = data.map.get_mut(key) {
            slot.readonly = readonly;
        } else if readonly {
            data.map.insert(key.into(), Slot { value: Value::Null, readonly });
            data.version += 1;
        }
    }

    /// Whether the whole object is read-only.
    pub fn is_readonly(&self) -> bool {
        read(&self.0).readonly
    }

    /// Makes the whole object read-only (or writable).
    pub fn set_readonly(&self, readonly: bool) {
        write(&self.0).readonly = readonly;
    }

    /// Removes all members, ignoring read-only flags.
    pub fn clear(&self) {
        let mut data = write(&self.0);
        data.map = IndexMap::new();
        data.version += 1;
    }

    /// Modification counter: changes when a member is added or removed,
    /// not when a member's value is replaced. A `for` loop over the object
    /// fails when it moves, like enumerating a .NET `Dictionary`.
    pub fn version(&self) -> u64 {
        read(&self.0).version
    }

    /// The member at `index` in insertion order.
    pub fn entry_at(&self, index: usize) -> Option<(Arc<str>, Value)> {
        read(&self.0).map.get_index(index).map(|(k, s)| (k.clone(), s.value.clone()))
    }

    /// Member names in order.
    pub fn keys(&self) -> Vec<Arc<str>> {
        read(&self.0).map.keys().cloned().collect()
    }

    /// Member values in order.
    pub fn values(&self) -> Vec<Value> {
        read(&self.0).map.values().map(|s| s.value.clone()).collect()
    }

    /// Members in order.
    pub fn entries(&self) -> Vec<(Arc<str>, Value)> {
        read(&self.0).map.iter().map(|(k, s)| (k.clone(), s.value.clone())).collect()
    }

    /// Reference identity.
    pub fn ptr_eq(&self, other: &Object) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    /// A stable identity for cycle detection.
    pub fn id(&self) -> usize {
        Arc::as_ptr(&self.0) as *const () as usize
    }

    /// A shallow copy (new object, same member references, flags kept per
    /// member, object writable).
    pub fn shallow_clone(&self) -> Object {
        let data = read(&self.0);
        Object(Arc::new(RwLock::new(ObjectData { map: data.map.clone(), readonly: false, version: 0 })))
    }

    /// Replaces the value of an existing member, keeping its read-only flag
    /// (adds a writable member when missing). Ignores object read-only.
    pub fn replace_keeping_flags(&self, key: &str, value: Value) {
        let mut data = write(&self.0);
        match data.map.get_mut(key) {
            Some(slot) => slot.value = value,
            None => {
                data.map.insert(key.into(), Slot { value, readonly: false });
                data.version += 1;
            }
        }
    }

    /// Copies every member of `other` into `self` (`import`). Members that
    /// are read-only in `self` are skipped; read-only flags are copied.
    pub fn import(&self, other: &Object) {
        if self.ptr_eq(other) {
            return;
        }
        let slots: Vec<(Arc<str>, Slot)> = read(&other.0).map.iter().map(|(k, s)| (k.clone(), s.clone())).collect();
        let mut data = write(&self.0);
        for (k, slot) in slots {
            // Members that are read-only here are kept (reference behavior);
            // the read-only flag of imported members is copied.
            if data.map.get(&k).is_some_and(|s| s.readonly) {
                continue;
            }
            if data.map.insert(k, slot).is_none() {
                data.version += 1;
            }
        }
    }

    pub(crate) fn weak(&self) -> WeakCollection {
        WeakCollection::Object(Arc::downgrade(&self.0))
    }

    pub(crate) fn force_clear(&self) {
        let mut data = write(&self.0);
        data.map = IndexMap::new();
        data.version += 1;
    }
}

impl<K: Into<Arc<str>>, V: Into<Value>> FromIterator<(K, V)> for Object {
    fn from_iter<I: IntoIterator<Item = (K, V)>>(iter: I) -> Self {
        let object = Object::new();
        for (k, v) in iter {
            object.insert(k, v);
        }
        object
    }
}

/// A weak handle on a collection allocated during a render, used to break
/// reference cycles once the render is over.
#[derive(Clone)]
pub(crate) enum WeakCollection {
    Array(std::sync::Weak<RwLock<ArrayData>>),
    Object(std::sync::Weak<RwLock<ObjectData>>),
}

impl WeakCollection {
    pub(crate) fn upgrade(&self) -> Option<Value> {
        match self {
            WeakCollection::Array(w) => w.upgrade().map(|a| Value::Array(Array(a))),
            WeakCollection::Object(w) => w.upgrade().map(|o| Value::Object(Object(o))),
        }
    }
}

/// A lazy integer range produced by `a..b` (inclusive) or `a..<b`.
///
/// Ranges count down when `start > end`, like the reference engine. Values
/// are computed on demand, never stored: a range costs the same whatever its
/// length, including big-integer bounds (`0..100000000000000000000`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Range(RangeRepr);

#[derive(Clone, Debug, PartialEq, Eq)]
enum RangeRepr {
    /// Both bounds fit in an `i64`.
    Int { start: i64, end: i64, inclusive: bool },
    /// At least one bound is a big integer.
    Big(Arc<BigRange>),
}

#[derive(Debug, PartialEq, Eq)]
struct BigRange {
    first: BigInt,
    /// Number of values (exact, possibly larger than `usize::MAX`).
    count: BigInt,
    descending: bool,
}

impl Range {
    /// A range over `i64` bounds.
    pub fn new(start: i64, end: i64, inclusive: bool) -> Self {
        Range(RangeRepr::Int { start, end, inclusive })
    }

    /// A range over arbitrary integer bounds. Bounds that fit in an `i64`
    /// produce the same range as [`Range::new`].
    pub fn from_bigint(start: BigInt, end: BigInt, inclusive: bool) -> Self {
        if let (Ok(s), Ok(e)) = (i64::try_from(&start), i64::try_from(&end)) {
            return Self::new(s, e, inclusive);
        }
        let descending = end < start;
        let mut count = if descending { &start - &end } else { &end - &start };
        if inclusive {
            count += 1;
        }
        Range(RangeRepr::Big(Arc::new(BigRange { first: start, count, descending })))
    }

    /// Number of values, saturated to `usize::MAX`.
    pub fn len(&self) -> usize {
        match &self.0 {
            RangeRepr::Int { start, end, inclusive } => {
                let diff = (i128::from(*end) - i128::from(*start)).unsigned_abs();
                let n = if *inclusive { diff + 1 } else { diff };
                usize::try_from(n).unwrap_or(usize::MAX)
            }
            RangeRepr::Big(b) => usize::try_from(&b.count).unwrap_or(usize::MAX),
        }
    }

    /// Exact number of values, as an integer value.
    pub fn count(&self) -> Value {
        match &self.0 {
            RangeRepr::Int { .. } => Value::from(self.len()),
            RangeRepr::Big(b) => Value::from_bigint(b.count.clone()),
        }
    }

    /// Whether the range is empty.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The value at `index`.
    pub fn get(&self, index: usize) -> Option<Value> {
        if index >= self.len() {
            return None;
        }
        match &self.0 {
            RangeRepr::Int { start, end, .. } => {
                let index = i64::try_from(index).ok()?;
                let v = if start <= end { start.checked_add(index) } else { start.checked_sub(index) };
                v.map(Value::Int)
            }
            RangeRepr::Big(b) => {
                let index = BigInt::from(index);
                Some(Value::from_bigint(if b.descending { &b.first - index } else { &b.first + index }))
            }
        }
    }

    /// The value `index` positions before the last one. Exact even when the
    /// range holds more than `usize::MAX` values (where [`Self::len`]
    /// saturates).
    pub fn get_from_end(&self, index: usize) -> Option<Value> {
        match &self.0 {
            RangeRepr::Int { start, end, inclusive } => {
                let diff = i128::from(*end) - i128::from(*start);
                let len = diff.unsigned_abs() + u128::from(*inclusive);
                let index = u128::try_from(index).ok()?;
                if index >= len {
                    return None;
                }
                let offset = i128::try_from(len - 1 - index).ok()?;
                let value = if diff >= 0 { i128::from(*start) + offset } else { i128::from(*start) - offset };
                i64::try_from(value).ok().map(Value::Int)
            }
            RangeRepr::Big(b) => {
                let index = BigInt::from(index);
                if index >= b.count {
                    return None;
                }
                let offset = &b.count - 1 - index;
                Some(Value::from_bigint(if b.descending { &b.first - offset } else { &b.first + offset }))
            }
        }
    }

    /// Iterates the values lazily.
    pub fn iter(&self) -> impl Iterator<Item = Value> + '_ {
        (0..self.len()).map_while(|i| self.get(i))
    }

    /// Consumes the range into a lazy iterator over its values.
    pub fn into_values(self) -> impl Iterator<Item = Value> {
        (0..self.len()).map_while(move |i| self.get(i))
    }

    /// Short description for debugging.
    fn describe(&self) -> String {
        match &self.0 {
            RangeRepr::Int { start, end, inclusive } => {
                format!("{start}{}{end}", if *inclusive { ".." } else { "..<" })
            }
            RangeRepr::Big(b) => format!("{}, {} values{}", b.first, b.count, if b.descending { ", down" } else { "" }),
        }
    }
}
