//! The native value model.
//!
//! [`Value`] is a small enum (16 bytes of payload plus tag) whose heap
//! variants are reference counted. Arrays and objects have **reference
//! semantics**, as in the reference engine: `b = a; b[0] = 5` mutates the
//! array seen through `a`. They are therefore shared through an `Arc` with a
//! single `RwLock` per collection (or no lock once sealed, see
//! [`Value::seal`]), which keeps every value `Send + Sync` so
//! host data can be shared across threads and renders.
//!
//! The lock is an implementation detail behind [`Array`] and [`Object`]:
//! callers never hold a guard while user code runs, so evaluation cannot
//! deadlock on a collection.

use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock, RwLock, RwLockReadGuard, RwLockWriteGuard};

use indexmap::IndexMap;
use num_bigint::BigInt;
use rust_decimal::Decimal;

use crate::function::Function;
use crate::host::{HostData, HostValue};
use crate::time::{DateEnum, DateTime, TimeSpan};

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
    /// the two, so this variant reports `int` or `long` from its range.
    Int(i64),
    /// A `long` whose value fits in an `int`, where the reference engine
    /// does not fit it: `-2147483648`, `string.to_long`, the ticks of a time
    /// span. It computes and prints like the same [`Value::Int`]; only its
    /// type differs. Build integers with [`Value::long`] or `From`.
    Long(i32),
    /// An arbitrary precision integer (`bigint`), for values that do not fit
    /// in an `i64` (and the literal `-9223372036854775808`, which does).
    BigInt(Arc<BigInt>),
    /// A `double`.
    Double(f64),
    /// A `float` (single precision, `1.5f`).
    Float(f32),
    /// A `decimal` (`1.5m`).
    Decimal(Decimal),
    /// An immutable string.
    String(Arc<str>),
    /// One character of an enumerated string (.NET `char`). Operators treat
    /// it as a one-character string; it prints without quotes inside
    /// collections and never equals a string in `array.contains` or
    /// `array.uniq`.
    Char(char),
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
    /// The `day_of_week` or `kind` of a date (.NET enums): prints its name
    /// and computes with its number.
    DateEnum(DateEnum),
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

    /// Creates an integer value typed `long` whatever its size.
    pub fn long(value: i64) -> Value {
        i32::try_from(value).map_or(Value::Int(value), Value::Long)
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
        self.is_integer() || matches!(self, Value::Double(_) | Value::Float(_) | Value::Decimal(_))
    }

    /// Returns `true` for integer variants.
    pub fn is_integer(&self) -> bool {
        matches!(self, Value::Int(_) | Value::Long(_) | Value::BigInt(_))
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
            Value::Long(_) => "long",
            Value::BigInt(_) => "bigint",
            Value::Double(_) => "double",
            Value::Float(_) => "float",
            Value::Decimal(_) => "decimal",
            Value::String(_) => "string",
            Value::Char(_) => "Char",
            Value::Array(a) => {
                if a.is_iterator() {
                    "range"
                } else {
                    "array"
                }
            }
            Value::Object(o) if o.is_pair() => "KeyValuePair<string, Object>",
            Value::Object(_) => "object",
            Value::Range(_) => "range",
            Value::Function(_) => "function",
            Value::DateTime(_) => "DateTime",
            Value::TimeSpan(_) => "TimeSpan",
            Value::DateEnum(_) => "enum",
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

    /// Seals the value recursively: its arrays and objects become read-only
    /// for good, and reading them takes no lock and writes no shared
    /// memory, so threads rendering over one sealed model do not contend.
    ///
    /// Sealing cannot be undone. On a sealed collection, changes that
    /// respect read-only flags fail as on a frozen one, and the host-setup
    /// methods that ignore them (`insert`, `insert_many`, `clear`,
    /// `replace_keeping_flags`, `set_member_readonly`, `set_readonly`,
    /// `import` into it) do nothing. [`crate::Value`]s built by the serde
    /// bridge (`scribra::to_value`) and the engine's builtins and globals
    /// are sealed. Seal a model you build by hand and share between renders
    /// once it is complete.
    pub fn seal(&self) {
        let mut stack = vec![self.clone()];
        while let Some(v) = stack.pop() {
            match v {
                Value::Array(a) if a.seal_one() => {
                    if let Some(items) = a.sealed_items() {
                        stack.extend(items.iter().filter(|v| v.is_collection()).cloned());
                    }
                }
                Value::Object(o) if o.seal_one() => {
                    if let Some(data) = o.0.sealed() {
                        stack.extend(data.map.values().map(|s| &s.value).filter(|v| v.is_collection()).cloned());
                    }
                }
                _ => {}
            }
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
                Value::Array(a) => a.freeze_one(&mut stack),
                Value::Object(o) => o.freeze_one(&mut stack),
                _ => {}
            }
        }
    }

    /// An array or an object: the values [`Self::freeze`] and
    /// [`Self::seal`] descend into.
    #[inline]
    fn is_collection(&self) -> bool {
        matches!(self, Value::Array(_) | Value::Object(_))
    }
}

impl fmt::Debug for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Value::Null => f.write_str("null"),
            Value::Empty => f.write_str("empty"),
            Value::Bool(b) => write!(f, "{b}"),
            Value::Int(i) => write!(f, "{i}"),
            Value::Long(i) => write!(f, "{i}L"),
            Value::BigInt(i) => write!(f, "{i}n"),
            Value::Double(d) => write!(f, "{d:?}"),
            Value::Float(d) => write!(f, "{d:?}f"),
            Value::Decimal(d) => write!(f, "{d}m"),
            Value::String(s) => write!(f, "{s:?}"),
            Value::Char(c) => write!(f, "{c:?}"),
            Value::Array(a) => write!(f, "Array(len={})", a.len()),
            Value::Object(o) => write!(f, "Object(len={})", o.len()),
            Value::Range(r) => write!(f, "Range({})", r.describe()),
            Value::Function(func) => write!(f, "Function({})", func.name()),
            Value::DateTime(d) => write!(f, "DateTime({d:?})"),
            Value::TimeSpan(t) => write!(f, "TimeSpan({})", t.ticks),
            Value::DateEnum(e) => write!(f, "{e:?}"),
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

/// The storage of an array or object: behind a lock while it can change,
/// and, once sealed ([`Value::seal`]), immutable and read without any lock.
///
/// Sealing moves the data out of the lock into a `OnceLock`. Readers check
/// the sealed copy first, then take the lock and check again (a reader
/// that waited for the lock while the data was being sealed finds it
/// there). After sealing, the locked copy is an empty, read-only
/// placeholder: changes that respect read-only flags fail, and the few
/// host-setup changes that ignore them do nothing.
pub(crate) struct Storage<T: Nested> {
    /// Boxed so that the many collections never sealed do not reserve
    /// room for a second copy of their data.
    sealed: OnceLock<Box<T>>,
    live: RwLock<T>,
    /// Changes whenever an object gains or loses a member (with its
    /// `version`, under the write lock), and can be read without the lock:
    /// the render's variable cache checks it to know that a scope object
    /// still lacks a name ([`Object::stamp`]).
    stamp: AtomicU64,
}

impl<T: Nested + Default> Default for Storage<T> {
    fn default() -> Self {
        Self::new(T::default())
    }
}

/// A read view of a collection's data (see [`Storage`]).
pub(crate) enum DataRef<'a, T> {
    Sealed(&'a T),
    Live(RwLockReadGuard<'a, T>),
}

impl<T> std::ops::Deref for DataRef<'_, T> {
    type Target = T;

    #[inline]
    fn deref(&self) -> &T {
        match self {
            DataRef::Sealed(data) => data,
            DataRef::Live(guard) => guard,
        }
    }
}

impl<T: Nested> Storage<T> {
    fn new(data: T) -> Self {
        Self { sealed: OnceLock::new(), live: RwLock::new(data), stamp: AtomicU64::new(0) }
    }

    /// Storage sealed from the start: `data` never goes through the lock,
    /// and `placeholder` (marked like the one [`Self::seal`] leaves) stays
    /// behind it.
    fn new_sealed(data: T, placeholder: T) -> Self {
        Self { sealed: OnceLock::from(Box::new(data)), live: RwLock::new(placeholder), stamp: AtomicU64::new(0) }
    }

    #[inline]
    fn read(&self) -> DataRef<'_, T> {
        if let Some(data) = self.sealed.get() {
            return DataRef::Sealed(&**data);
        }
        let guard = read(&self.live);
        match self.sealed.get() {
            Some(data) => DataRef::Sealed(&**data),
            None => DataRef::Live(guard),
        }
    }

    #[inline]
    fn write(&self) -> RwLockWriteGuard<'_, T> {
        write(&self.live)
    }

    /// Marks a change of members (see [`Self::stamp`](field@Storage::stamp)).
    #[inline]
    fn touch(&self) {
        self.stamp.fetch_add(1, Ordering::Release);
    }

    #[inline]
    fn sealed(&self) -> Option<&T> {
        self.sealed.get().map(|data| &**data)
    }

    fn is_sealed(&self) -> bool {
        self.sealed.get().is_some()
    }
}

impl<T: Nested + Default> Storage<T> {
    /// Moves the data to the sealed copy, after `mark` (which also runs on
    /// the placeholder left behind). `false` when it was already sealed.
    fn seal(&self, mark: impl Fn(&mut T)) -> bool {
        if self.is_sealed() {
            return false;
        }
        let mut live = self.write();
        if self.is_sealed() {
            return false;
        }
        let mut data = std::mem::take(&mut *live);
        mark(&mut data);
        mark(&mut live);
        // the write lock is held: nobody else can be sealing
        let _ = self.sealed.set(Box::new(data));
        true
    }
}

/// The data of a collection, which can give up the collections it holds.
pub(crate) trait Nested {
    /// Moves every array and object held directly into `pending`, leaving
    /// `null` in their place.
    fn take_nested(&mut self, pending: &mut Vec<Value>);
}

/// Moves `value` into `pending` if it is a collection.
#[inline]
fn take_collection(value: &mut Value, pending: &mut Vec<Value>) {
    if value.is_collection() {
        pending.push(std::mem::take(value));
    }
}

impl<T: Nested> Storage<T> {
    fn take_nested(&mut self, pending: &mut Vec<Value>) {
        if let Some(data) = self.sealed.get_mut() {
            data.take_nested(pending);
        }
        self.live.get_mut().unwrap_or_else(std::sync::PoisonError::into_inner).take_nested(pending);
    }
}

impl<T: Nested> Drop for Storage<T> {
    /// Drops nested collections iteratively. A template can nest them as
    /// deep as its loop limit allows (`a = [a]` in a loop), and one native
    /// frame per level would overflow the stack, which aborts the process
    /// (ADR 0014). Collections of scalars allocate nothing here.
    fn drop(&mut self) {
        let mut pending = Vec::new();
        self.take_nested(&mut pending);
        while let Some(value) = pending.pop() {
            // Only the last owner gets the storage; it is dropped here,
            // already without nested collections.
            match value {
                Value::Array(a) => {
                    if let Some(mut storage) = Arc::into_inner(a.0) {
                        storage.take_nested(&mut pending);
                    }
                }
                Value::Object(o) => {
                    if let Some(mut storage) = Arc::into_inner(o.0) {
                        storage.take_nested(&mut pending);
                    }
                }
                _ => {}
            }
        }
    }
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
    /// An array node of host data (ADR 0024); `items` is then empty and
    /// [`ArrayData::list`] reads the node.
    host: Option<Box<HostArray>>,
    /// Bumped by every change to `items`, like a .NET `List<T>` version:
    /// a `for` loop that enumerates the array directly fails when it moves.
    version: u64,
}

impl ArrayData {
    /// The items to read: a host node's converted items.
    #[inline]
    fn list(&self) -> &[Value] {
        match &self.host {
            Some(host) => host.converted(),
            None => &self.items,
        }
    }
}

impl Nested for ArrayData {
    #[inline]
    fn take_nested(&mut self, pending: &mut Vec<Value>) {
        for value in &mut self.items {
            take_collection(value, pending);
        }
        if let Some(members) = &mut self.members {
            for value in members.values_mut() {
                take_collection(value, pending);
            }
        }
        if let Some(items) = self.host.as_mut().and_then(|host| host.converted.get_mut()) {
            for value in items {
                take_collection(value, pending);
            }
        }
    }
}

/// A shared, growable array of values.
#[derive(Clone, Default)]
pub struct Array(Arc<Storage<ArrayData>>);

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
        Array(Arc::new(Storage::new(ArrayData {
            items,
            readonly: false,
            iterator: false,
            members: None,
            version: 0,
            host: None,
        })))
    }

    /// Creates a sealed array (see [`Value::seal`]): read-only for good and
    /// read without locks. Collections among the items are sealed too.
    /// Cheaper than [`Self::from_vec`] followed by [`Value::seal`].
    pub fn sealed(items: Vec<Value>) -> Self {
        for item in items.iter().filter(|v| v.is_collection()) {
            item.seal();
        }
        let data = ArrayData { items, readonly: true, iterator: false, members: None, version: 0, host: None };
        Array(Arc::new(Storage::new_sealed(data, ArrayData { readonly: true, ..ArrayData::default() })))
    }

    /// An array node of host data, read in place (ADR 0024, [`HostData`]):
    /// sealed; a `for` loop reads its items one by one, anything else
    /// converts it once.
    pub fn host(data: Arc<dyn HostData>, node: u32) -> Self {
        let host = HostArray { node: HostRef { data, node }, converted: OnceLock::new() };
        let data = ArrayData { readonly: true, host: Some(Box::new(host)), ..ArrayData::default() };
        Array(Arc::new(Storage::new_sealed(data, ArrayData { readonly: true, ..ArrayData::default() })))
    }

    /// Creates an array standing for a lazy sequence of the reference
    /// engine (results of `array.filter`, `array.limit`, ...).
    pub fn new_iterator(items: Vec<Value>) -> Self {
        let array = Self::from_vec(items);
        array.0.write().iterator = true;
        array
    }

    /// Whether this array stands for a lazy sequence.
    pub fn is_iterator(&self) -> bool {
        self.0.read().iterator
    }

    /// Creates an empty array with capacity.
    pub fn with_capacity(capacity: usize) -> Self {
        Self::from_vec(Vec::with_capacity(capacity))
    }

    /// Number of items.
    #[inline]
    pub fn len(&self) -> usize {
        let data = self.0.read();
        match &data.host {
            Some(host) => host.len(),
            None => data.items.len(),
        }
    }

    /// `true` when there are no items.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Returns the item at `index`.
    pub fn get(&self, index: usize) -> Option<Value> {
        self.0.read().list().get(index).cloned()
    }

    /// The item at `index` and the number of items, read under one lock.
    /// A `for` loop reads its items this way: a host array (ADR 0024) gives
    /// them without being converted.
    #[inline]
    pub(crate) fn get_with_len(&self, index: usize) -> (Option<Value>, usize) {
        let data = self.0.read();
        match &data.host {
            Some(host) => (host.item(index), host.len()),
            None => (data.items.get(index).cloned(), data.items.len()),
        }
    }

    /// The number of items and [`Self::version`], read under one lock.
    #[inline]
    pub(crate) fn len_and_version(&self) -> (usize, u64) {
        let data = self.0.read();
        match &data.host {
            Some(host) => (host.len(), data.version),
            None => (data.items.len(), data.version),
        }
    }

    /// Sets the item at `index`, growing the array with `null`s if needed
    /// (like the reference `ScriptArray` indexer).
    pub fn set(&self, index: usize, value: Value) -> Result<(), ReadOnlyError> {
        let mut data = self.0.write();
        if data.readonly {
            return Err(ReadOnlyError);
        }
        if index >= data.items.len() {
            // reserve first: an impossible size fails here instead of aborting
            // (callers check the collection budget before growing)
            let extra = index + 1 - data.items.len();
            if data.items.try_reserve_exact(extra).is_err() {
                return Err(ReadOnlyError);
            }
            data.items.resize(index + 1, Value::Null);
        }
        data.items[index] = value;
        data.version += 1;
        Ok(())
    }

    /// Appends a value.
    pub fn push(&self, value: Value) -> Result<(), ReadOnlyError> {
        let mut data = self.0.write();
        if data.readonly {
            return Err(ReadOnlyError);
        }
        data.items.push(value);
        data.version += 1;
        Ok(())
    }

    /// Inserts a value at `index` (clamped to the length).
    pub fn insert(&self, index: usize, value: Value) -> Result<(), ReadOnlyError> {
        let mut data = self.0.write();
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
        let mut data = self.0.write();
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
        let mut data = self.0.write();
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
        let mut data = self.0.write();
        data.items = Vec::new();
        data.members = None;
        data.version += 1;
    }

    /// A snapshot of the items (cheap: values are reference counted).
    pub fn to_vec(&self) -> Vec<Value> {
        self.0.read().list().to_vec()
    }

    /// Copies the items in `range` (clamped to the current length).
    pub fn to_vec_range(&self, range: std::ops::Range<usize>) -> Vec<Value> {
        let data = self.0.read();
        let items = data.list();
        let end = range.end.min(items.len());
        let start = range.start.min(end);
        items[start..end].to_vec()
    }

    /// Modification counter of the items (see [`Object::version`]).
    pub fn version(&self) -> u64 {
        self.0.read().version
    }

    /// Runs `f` with a borrowed view of the items. `f` must not call back
    /// into the script engine.
    pub fn with_items<R>(&self, f: impl FnOnce(&[Value]) -> R) -> R {
        f(self.0.read().list())
    }

    /// Whether the array is read-only.
    pub fn is_readonly(&self) -> bool {
        self.0.read().readonly
    }

    /// Makes the array read-only (or writable). A sealed array stays
    /// read-only.
    pub fn set_readonly(&self, readonly: bool) {
        let mut data = self.0.write();
        if !self.0.is_sealed() {
            data.readonly = readonly;
        }
    }

    /// Whether the array is sealed (see [`Value::seal`]).
    pub fn is_sealed(&self) -> bool {
        self.0.is_sealed()
    }

    fn seal_one(&self) -> bool {
        self.0.seal(|d| d.readonly = true)
    }

    /// Makes this array read-only and queues its collections on `stack`
    /// (one step of [`Value::freeze`]). Nothing when it already was.
    fn freeze_one(&self, stack: &mut Vec<Value>) {
        if self.0.is_sealed() {
            return;
        }
        let mut data = self.0.write();
        if data.readonly {
            return;
        }
        data.readonly = true;
        stack.extend(data.items.iter().filter(|v| v.is_collection()).cloned());
    }

    /// The items of a sealed array, borrowed without a lock; `None` when
    /// the array is not sealed.
    #[inline]
    pub fn sealed_items(&self) -> Option<&[Value]> {
        self.0.sealed().map(|d| d.list())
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
        let data = self.0.read();
        Array(Arc::new(Storage::new(ArrayData {
            items: data.list().to_vec(),
            readonly: false,
            iterator: false,
            members: data.members.clone(),
            version: 0,
            host: None,
        })))
    }

    /// Gets an extra named member.
    pub fn get_member(&self, name: &str) -> Option<Value> {
        self.0.read().members.as_ref().and_then(|m| m.get(name).cloned())
    }

    /// Sets an extra named member.
    pub fn set_member(&self, name: &str, value: Value) -> Result<(), ReadOnlyError> {
        let mut data = self.0.write();
        if data.readonly {
            return Err(ReadOnlyError);
        }
        data.members.get_or_insert_with(IndexMap::new).insert(name.into(), value);
        Ok(())
    }

    /// Names of the extra members.
    pub fn member_names(&self) -> Vec<Arc<str>> {
        self.0.read().members.as_ref().map(|m| m.keys().cloned().collect()).unwrap_or_default()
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

/// Objects with at most this many members keep them in a vector searched
/// in order: comparing a few short names costs less than hashing one, and
/// most objects are small (rows, `for`, scopes). Bigger ones use a map.
const SMALL_OBJECT: usize = 8;

/// Whether two member names are equal: the address first (names from one
/// compiled page share their allocation, see the parser's `name`), then
/// length and first byte, so most different names never reach `memcmp`.
#[inline]
pub(crate) fn same_name(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && (std::ptr::eq(a.as_ptr(), b.as_ptr()) || (a.as_bytes().first() == b.as_bytes().first() && a == b))
}

/// The member map of a big object. Its hasher is chosen per map: seeded
/// SipHash (the standard library's, resistant to hash flooding) for every
/// map a template can add names to, or [`FixedHasher`] for a read-only map
/// (the builtins and their namespaces), which no template can add names to:
/// flooding needs many inserted names that collide, and looking names up
/// in a map whose names the host chose cannot do that. A fixed map that
/// gets a new name goes back to SipHash first ([`Members::insert`]).
type NameMap = IndexMap<Arc<str>, Slot, NameState>;

/// The hasher of a [`NameMap`]: seeded, or fixed (`None`).
#[derive(Clone)]
struct NameState(Option<std::hash::RandomState>);

impl NameState {
    fn seeded() -> Self {
        NameState(Some(std::hash::RandomState::new()))
    }

    fn is_fixed(&self) -> bool {
        self.0.is_none()
    }
}

impl std::hash::BuildHasher for NameState {
    type Hasher = NameHasher;

    fn build_hasher(&self) -> NameHasher {
        match &self.0 {
            Some(state) => NameHasher::Seeded(state.build_hasher()),
            None => NameHasher::Fixed(FixedHasher(0)),
        }
    }
}

enum NameHasher {
    Seeded(std::hash::DefaultHasher),
    Fixed(FixedHasher),
}

impl std::hash::Hasher for NameHasher {
    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        match self {
            NameHasher::Seeded(h) => h.write(bytes),
            NameHasher::Fixed(h) => h.write(bytes),
        }
    }

    #[inline]
    fn write_u8(&mut self, byte: u8) {
        match self {
            NameHasher::Seeded(h) => h.write_u8(byte),
            NameHasher::Fixed(h) => h.write_u8(byte),
        }
    }

    #[inline]
    fn finish(&self) -> u64 {
        match self {
            NameHasher::Seeded(h) => h.finish(),
            NameHasher::Fixed(h) => h.finish(),
        }
    }
}

/// A fast multiply-rotate hash of a name, eight bytes at a time. Not
/// seeded: only for maps no template can add names to (see [`NameMap`]).
struct FixedHasher(u64);

impl FixedHasher {
    const K: u64 = 0xf135_7aea_2e62_a9c5;

    #[inline]
    fn mix(&mut self, word: u64) {
        self.0 = (self.0 ^ word).wrapping_mul(Self::K).rotate_left(26);
    }
}

impl std::hash::Hasher for FixedHasher {
    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        let (chunks, rest) = bytes.as_chunks::<8>();
        for chunk in chunks {
            self.mix(u64::from_le_bytes(*chunk));
        }
        let mut word = [0u8; 8];
        word[..rest.len()].copy_from_slice(rest);
        self.mix(u64::from_le_bytes(word) ^ ((bytes.len() as u64) << 56));
    }

    #[inline]
    fn write_u8(&mut self, byte: u8) {
        self.mix(u64::from(byte));
    }

    #[inline]
    fn finish(&self) -> u64 {
        let h = self.0;
        (h ^ (h >> 29)).wrapping_mul(Self::K) ^ (h >> 32)
    }
}

/// The members of an object, in insertion order.
#[derive(Clone, Debug)]
enum Members {
    Small(Vec<(Arc<str>, Slot)>),
    Large(LargeMembers),
    /// An object node of host data (ADR 0024), converted on first use by
    /// anything but a member read ([`Members::resolved`]).
    Host(HostMembers),
}

/// A node of [`HostData`] (ADR 0024).
#[derive(Clone)]
pub(crate) struct HostRef {
    data: Arc<dyn HostData>,
    node: u32,
}

impl fmt::Debug for HostRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "HostRef({})", self.node)
    }
}

impl HostRef {
    fn resolve(&self, value: HostValue) -> Value {
        match value {
            HostValue::Value(value) => {
                if value.is_collection() {
                    value.seal();
                }
                value
            }
            HostValue::Object(node) => Value::Object(Object::host(Arc::clone(&self.data), node)),
            HostValue::Array(node) => Value::Array(Array::host(Arc::clone(&self.data), node)),
        }
    }

    fn member(&self, name: &str) -> Option<Value> {
        self.data.member(self.node, name).map(|v| self.resolve(v))
    }

    fn item(&self, index: usize) -> Option<Value> {
        self.data.item(self.node, index).map(|v| self.resolve(v))
    }

    fn len(&self) -> usize {
        self.data.len(self.node)
    }

    /// The object node converted: its members in order.
    fn members(&self) -> Members {
        let keys = self.data.keys(self.node);
        let mut members = Members::with_capacity(keys.len());
        for key in keys {
            if let Some(value) = self.member(&key) {
                members.insert(key, Slot { value, readonly: false });
            }
        }
        members
    }

    /// The array node converted: its items in order.
    fn items(&self) -> Vec<Value> {
        (0..self.len()).map(|i| self.item(i).unwrap_or(Value::Null)).collect()
    }
}

/// [`Members::Host`]: the node and, once converted, its members.
#[derive(Clone, Debug)]
struct HostMembers {
    node: HostRef,
    converted: OnceLock<Box<Members>>,
}

impl HostMembers {
    /// Member `name`, from the converted members once there are some.
    #[cold]
    #[inline(never)]
    fn member(&self, name: &str) -> Option<Value> {
        match self.converted.get() {
            Some(members) => members.get(name).map(|slot| slot.value.clone()),
            None => self.node.member(name),
        }
    }

    #[cold]
    #[inline(never)]
    fn converted(&self) -> &Members {
        self.converted.get_or_init(|| Box::new(self.node.members()))
    }
}

/// [`ArrayData::host`]: the node and, once converted, its items.
#[derive(Debug)]
struct HostArray {
    node: HostRef,
    converted: OnceLock<Vec<Value>>,
}

impl HostArray {
    #[cold]
    #[inline(never)]
    fn converted(&self) -> &[Value] {
        self.converted.get_or_init(|| self.node.items())
    }

    /// The length, without converting the node.
    #[cold]
    #[inline(never)]
    fn len(&self) -> usize {
        match self.converted.get() {
            Some(items) => items.len(),
            None => self.node.len(),
        }
    }

    /// Item `index`, without converting the node: a new host collection
    /// for a child node until the array is converted.
    #[cold]
    #[inline(never)]
    fn item(&self, index: usize) -> Option<Value> {
        match self.converted.get() {
            Some(items) => items.get(index).cloned(),
            None => (index < self.node.len()).then(|| self.node.item(index).unwrap_or(Value::Null)),
        }
    }
}

/// The map of a big object, with a 64-bit filter of its names: a name whose
/// bit is not set is not in the map, found without hashing it. Lookups that
/// miss are common: a builtin name (`string`) is looked for in every scope
/// above the builtins. Removing a name leaves its bit (a later miss then
/// just hashes).
#[derive(Clone, Debug)]
struct LargeMembers {
    map: NameMap,
    filter: u64,
}

impl LargeMembers {
    fn new(map: NameMap) -> Self {
        let filter = map.keys().fold(0, |f, k| f | name_bit(k));
        LargeMembers { map, filter }
    }

    #[inline]
    fn may_contain(&self, key: &str) -> bool {
        self.filter & name_bit(key) != 0
    }

    #[inline]
    fn get(&self, key: &str) -> Option<&Slot> {
        if !self.may_contain(key) {
            return None;
        }
        self.map.get(key)
    }

    #[inline]
    fn get_mut(&mut self, key: &str) -> Option<&mut Slot> {
        if !self.may_contain(key) {
            return None;
        }
        self.map.get_mut(key)
    }

    #[inline]
    fn get_index_of(&self, key: &str) -> Option<usize> {
        if !self.may_contain(key) {
            return None;
        }
        self.map.get_index_of(key)
    }

    fn contains_key(&self, key: &str) -> bool {
        self.get(key).is_some()
    }

    fn insert(&mut self, key: Arc<str>, slot: Slot) -> Option<Slot> {
        self.filter |= name_bit(&key);
        self.map.insert(key, slot)
    }
}

impl std::ops::Deref for LargeMembers {
    type Target = NameMap;

    fn deref(&self) -> &NameMap {
        &self.map
    }
}

impl std::ops::DerefMut for LargeMembers {
    /// For reads, order changes and removals only: names added through
    /// this would miss the filter (use [`LargeMembers::insert`]).
    fn deref_mut(&mut self) -> &mut NameMap {
        &mut self.map
    }
}

/// The filter bit of a name ([`LargeMembers`]): from its length and its
/// first and last bytes, so it costs a few instructions.
#[inline]
fn name_bit(name: &str) -> u64 {
    let bytes = name.as_bytes();
    let (first, last) = (bytes.first().copied().unwrap_or(0), bytes.last().copied().unwrap_or(0));
    let mix = (bytes.len() as u32).wrapping_mul(0x9e37_79b9)
        ^ u32::from(first).wrapping_mul(0x85eb_ca6b)
        ^ u32::from(last).wrapping_mul(0xc2b2_ae35);
    1 << (mix >> 26)
}

impl Default for Members {
    fn default() -> Self {
        Members::Small(Vec::new())
    }
}

impl Members {
    fn with_capacity(capacity: usize) -> Self {
        if capacity <= SMALL_OBJECT {
            Members::Small(Vec::with_capacity(capacity))
        } else {
            Members::Large(LargeMembers::new(IndexMap::with_capacity_and_hasher(capacity, NameState::seeded())))
        }
    }

    /// The members to read: a host node's converted members.
    #[inline]
    fn resolved(&self) -> &Members {
        match self {
            Members::Host(host) => host.converted(),
            members => members,
        }
    }

    /// Before a change: a host node becomes its converted members (never
    /// reached through a sealed object, which is never changed).
    fn own(&mut self) {
        if let Members::Host(host) = self {
            *self = host.converted().clone();
        }
    }

    fn len(&self) -> usize {
        match self.resolved() {
            Members::Small(v) => v.len(),
            Members::Large(m) => m.len(),
            Members::Host(_) => 0,
        }
    }

    fn position(v: &[(Arc<str>, Slot)], key: &str) -> Option<usize> {
        v.iter().position(|(k, _)| same_name(k, key))
    }

    fn contains_key(&self, key: &str) -> bool {
        self.get(key).is_some()
    }

    fn get(&self, key: &str) -> Option<&Slot> {
        match self.resolved() {
            Members::Small(v) => Self::position(v, key).map(|i| &v[i].1),
            Members::Large(m) => m.get(key),
            Members::Host(_) => None,
        }
    }

    /// [`Self::get`], trying the position in `hint` first and leaving there
    /// the position found: objects read in a loop (rows) usually have the
    /// same members in the same order. A wrong hint costs one comparison.
    #[inline]
    fn get_hinted(&self, key: &str, hint: &std::cell::Cell<u8>) -> Option<&Slot> {
        match self.resolved() {
            Members::Small(v) => {
                if let Some((name, slot)) = v.get(usize::from(hint.get()))
                    && same_name(name, key)
                {
                    return Some(slot);
                }
                let i = Self::position(v, key)?;
                hint.set(i as u8);
                Some(&v[i].1)
            }
            Members::Large(m) => m.get(key),
            Members::Host(_) => None,
        }
    }

    fn get_mut(&mut self, key: &str) -> Option<&mut Slot> {
        self.own();
        match self {
            Members::Small(v) => Self::position(v, key).map(|i| &mut v[i].1),
            Members::Large(m) => m.get_mut(key),
            Members::Host(_) => None,
        }
    }

    fn slot_at_mut(&mut self, index: usize) -> Option<&mut Slot> {
        self.own();
        match self {
            Members::Small(v) => v.get_mut(index).map(|(_, s)| s),
            Members::Large(m) => m.get_index_mut(index).map(|(_, s)| s),
            Members::Host(_) => None,
        }
    }

    fn get_index(&self, index: usize) -> Option<(&Arc<str>, &Slot)> {
        match self.resolved() {
            Members::Small(v) => v.get(index).map(|(k, s)| (k, s)),
            Members::Large(m) => m.get_index(index),
            Members::Host(_) => None,
        }
    }

    /// Inserts or replaces a member; returns the replaced slot. A new
    /// member goes last.
    fn insert(&mut self, key: Arc<str>, slot: Slot) -> Option<Slot> {
        self.own();
        match self {
            Members::Small(v) => {
                if let Some(i) = Self::position(v, &key) {
                    return Some(std::mem::replace(&mut v[i].1, slot));
                }
                if v.len() < SMALL_OBJECT {
                    v.push((key, slot));
                    return None;
                }
                let mut map = IndexMap::with_capacity_and_hasher(SMALL_OBJECT * 2, NameState::seeded());
                map.extend(v.drain(..));
                map.insert(key, slot);
                *self = Members::Large(LargeMembers::new(map));
                None
            }
            Members::Large(m) => {
                // a new name in a fixed-hash map: back to the seeded hasher first
                if m.hasher().is_fixed() && !m.contains_key(&key) {
                    Self::rehash(m, NameState::seeded());
                }
                m.insert(key, slot)
            }
            Members::Host(_) => None,
        }
    }

    /// Moves a big read-only object to the fixed hasher (see [`NameMap`]).
    fn freeze(&mut self) {
        self.own();
        if let Members::Large(m) = self
            && !m.hasher().is_fixed()
        {
            Self::rehash(m, NameState(None));
        }
    }

    fn rehash(m: &mut LargeMembers, state: NameState) {
        let mut rebuilt = IndexMap::with_capacity_and_hasher(m.len() + 1, state);
        rebuilt.extend(m.drain(..));
        *m = LargeMembers::new(rebuilt);
    }

    /// Removes a member, keeping the order of the others.
    fn shift_remove(&mut self, key: &str) -> Option<Slot> {
        self.own();
        match self {
            Members::Small(v) => Self::position(v, key).map(|i| v.remove(i).1),
            Members::Large(m) => m.shift_remove(key),
            Members::Host(_) => None,
        }
    }

    fn iter(&self) -> impl Iterator<Item = (&Arc<str>, &Slot)> + '_ {
        let (small, large) = match self.resolved() {
            Members::Small(v) => (Some(v.iter().map(|(k, s)| (k, s))), None),
            Members::Large(m) => (None, Some(m.iter())),
            Members::Host(_) => (None, None),
        };
        small.into_iter().flatten().chain(large.into_iter().flatten())
    }

    fn keys(&self) -> impl Iterator<Item = &Arc<str>> + '_ {
        self.iter().map(|(k, _)| k)
    }

    fn values(&self) -> impl Iterator<Item = &Slot> + '_ {
        self.iter().map(|(_, s)| s)
    }
}

#[derive(Default)]
pub(crate) struct ObjectData {
    map: Members,
    readonly: bool,
    /// Whether this is a `{key, value}` pair ([`Object::is_pair`]).
    pair: bool,
    /// Bumped when a member is added or removed (not when a value is
    /// replaced), like a .NET `Dictionary` version.
    version: u64,
}

impl Nested for Members {
    #[inline]
    fn take_nested(&mut self, pending: &mut Vec<Value>) {
        match self {
            Members::Small(members) => {
                for (_, slot) in members {
                    take_collection(&mut slot.value, pending);
                }
            }
            Members::Large(members) => {
                for slot in members.map.values_mut() {
                    take_collection(&mut slot.value, pending);
                }
            }
            Members::Host(host) => {
                if let Some(members) = host.converted.get_mut() {
                    members.take_nested(pending);
                }
            }
        }
    }
}

impl Nested for ObjectData {
    #[inline]
    fn take_nested(&mut self, pending: &mut Vec<Value>) {
        self.map.take_nested(pending);
    }
}

/// A shared, insertion-ordered map from names to values (the reference
/// engine's `ScriptObject`).
#[derive(Clone, Default)]
pub struct Object(Arc<Storage<ObjectData>>);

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

    /// Creates an empty object with room for `capacity` members.
    pub fn with_capacity(capacity: usize) -> Self {
        Object(Arc::new(Storage::new(ObjectData { map: Members::with_capacity(capacity), ..ObjectData::default() })))
    }

    /// Creates a sealed object (see [`Value::seal`]) from its members, in
    /// order (a repeated name keeps its first place and its last value):
    /// read-only for good and read without locks. Collections among the
    /// values are sealed too. Cheaper than building the object with
    /// [`Self::insert`] and sealing it.
    pub fn sealed<K: Into<Arc<str>>, V: Into<Value>>(members: impl IntoIterator<Item = (K, V)>) -> Self {
        let members = members.into_iter();
        let mut map = Members::with_capacity(members.size_hint().0);
        for (name, value) in members {
            let value = value.into();
            if value.is_collection() {
                value.seal();
            }
            map.insert(name.into(), Slot { value, readonly: false });
        }
        let data = ObjectData { map, readonly: true, ..ObjectData::default() };
        Object(Arc::new(Storage::new_sealed(data, ObjectData { readonly: true, ..ObjectData::default() })))
    }

    /// An object node of host data, read in place (ADR 0024, [`HostData`]):
    /// sealed; a member read asks the host for that member, anything else
    /// converts the node once.
    pub fn host(data: Arc<dyn HostData>, node: u32) -> Self {
        let members = Members::Host(HostMembers { node: HostRef { data, node }, converted: OnceLock::new() });
        let data = ObjectData { map: members, readonly: true, ..ObjectData::default() };
        Object(Arc::new(Storage::new_sealed(data, ObjectData { readonly: true, ..ObjectData::default() })))
    }

    /// Makes this object the pair a member of an enumerated object is
    /// (see [`Self::is_pair`]): read-only for good.
    pub(crate) fn mark_pair(&self) {
        let mut data = self.0.write();
        data.pair = true;
        data.readonly = true;
    }

    /// Whether this is a `{key, value}` pair, an item of an enumerated
    /// object (.NET `KeyValuePair`). A pair is read like an object, but it is
    /// not a dictionary: it is read-only, cannot be enumerated, and equals
    /// any pair with the same key and value.
    pub fn is_pair(&self) -> bool {
        self.0.read().pair
    }

    /// Member `name` of a host object read in place: `None` when this is
    /// not a host object, `Some(None)` when it has no such member.
    #[inline]
    pub(crate) fn host_member(&self, name: &str) -> Option<Option<Value>> {
        let Members::Host(host) = &self.0.sealed()?.map else { return None };
        Some(host.member(name))
    }

    /// Calls `f` for each `(key, value)` of a sealed object without taking a
    /// lock or copying its entries. Returns `None` when the object is not
    /// sealed.
    pub fn for_each_sealed<E>(
        &self,
        mut f: impl FnMut(&Arc<str>, &Value) -> std::result::Result<(), E>,
    ) -> Option<std::result::Result<(), E>> {
        let data = self.0.sealed()?;
        for (k, slot) in data.map.iter() {
            if let Err(e) = f(k, &slot.value) {
                return Some(Err(e));
            }
        }
        Some(Ok(()))
    }

    /// Number of members.
    pub fn len(&self) -> usize {
        self.0.read().map.len()
    }

    /// `true` without members.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Whether a member exists.
    pub fn contains_key(&self, key: &str) -> bool {
        self.0.read().map.contains_key(key)
    }

    /// Gets a member.
    pub fn get(&self, key: &str) -> Option<Value> {
        self.0.read().map.get(key).map(|s| s.value.clone())
    }

    /// [`Self::get`] with a position hint (see `Members::get_hinted`).
    #[inline]
    pub(crate) fn get_hinted(&self, key: &str, hint: &std::cell::Cell<u8>) -> Option<Value> {
        self.0.read().map.get_hinted(key, hint).map(|s| s.value.clone())
    }

    /// [`Self::sealed_get`] with a position hint (see `Members::get_hinted`).
    #[inline]
    pub(crate) fn sealed_get_hinted(&self, key: &str, hint: &std::cell::Cell<u8>) -> Option<Option<&Value>> {
        self.0.sealed().map(|d| d.map.get_hinted(key, hint).map(|slot| &slot.value))
    }

    /// Runs `f` with a borrowed member (`None` when missing), without
    /// cloning it. The object's lock, if it is not sealed, is held while
    /// `f` runs: `f` must not call back into the script engine or change
    /// collections.
    #[inline]
    pub fn with_member<R>(&self, key: &str, f: impl FnOnce(Option<&Value>) -> R) -> R {
        let data = self.0.read();
        f(data.map.get(key).map(|slot| &slot.value))
    }

    /// Whether `key` can be written (the object and the member are not
    /// read-only).
    pub fn can_write(&self, key: &str) -> bool {
        let data = self.0.read();
        !data.readonly && data.map.get(key).is_none_or(|s| !s.readonly)
    }

    /// Sets a member. Fails when the object or the member is read-only.
    pub fn set(&self, key: impl Into<Arc<str>>, value: Value) -> Result<(), ReadOnlyError> {
        self.set_with(key, value, false)
    }

    /// Sets a member and its read-only flag.
    pub fn set_with(&self, key: impl Into<Arc<str>>, value: Value, readonly: bool) -> Result<(), ReadOnlyError> {
        let key = key.into();
        self.set_shared(&key, value, readonly)
    }

    /// Like [`set_with`](Self::set_with), but clones `key` only when the
    /// member is new.
    ///
    /// Names in a compiled template are shared by every thread that renders
    /// it. Cloning one on each assignment makes all those threads write the
    /// same reference count, which serializes them. Updating an existing
    /// member through this method does not touch the count.
    pub fn set_shared(&self, key: &Arc<str>, value: Value, readonly: bool) -> Result<(), ReadOnlyError> {
        let mut data = self.0.write();
        if data.readonly {
            return Err(ReadOnlyError);
        }
        match data.map.get_mut(key) {
            Some(slot) if slot.readonly => Err(ReadOnlyError),
            Some(slot) => {
                slot.value = value;
                slot.readonly = readonly;
                Ok(())
            }
            None => {
                data.map.insert(Arc::clone(key), Slot { value, readonly });
                data.version += 1;
                self.0.touch();
                Ok(())
            }
        }
    }

    /// Inserts a member, ignoring read-only flags (host setup).
    pub fn insert(&self, key: impl Into<Arc<str>>, value: impl Into<Value>) {
        let mut data = self.0.write();
        if data.map.insert(key.into(), Slot { value: value.into(), readonly: false }).is_none() {
            data.version += 1;
            self.0.touch();
        }
    }

    /// Inserts several members under one lock, ignoring read-only flags
    /// (host setup, loop state). A member that exists keeps its key, so
    /// updating one allocates nothing.
    pub fn insert_many(&self, entries: impl IntoIterator<Item = (&'static str, Value)>) {
        let mut data = self.0.write();
        // members usually come in the order they were added: try the one
        // after the last found first
        let mut next = 0;
        for (key, value) in entries {
            let at = match &data.map {
                Members::Small(v) => match v.get(next) {
                    Some((k, _)) if same_name(k, key) => Some(next),
                    _ => Members::position(v, key),
                },
                Members::Large(m) => m.get_index_of(key),
                Members::Host(_) => None,
            };
            match at.and_then(|i| data.map.slot_at_mut(i).map(|slot| (i, slot))) {
                Some((i, slot)) => {
                    *slot = Slot { value, readonly: false };
                    next = i + 1;
                }
                None => {
                    data.map.insert(key.into(), Slot { value, readonly: false });
                    data.version += 1;
                    self.0.touch();
                    next = data.map.len();
                }
            }
        }
    }

    /// Loop-state fast path: overwrites the values of the members at
    /// positions `first..first + N` (insertion order), ignoring read-only
    /// flags like [`Self::insert_many`], when the object's
    /// [`Self::version`] is still `version`, so those positions hold the
    /// members the caller wrote before. No key is compared. Gives the
    /// values back, writing nothing, when the version changed (a member
    /// was added or removed) or the positions do not exist.
    pub(crate) fn overwrite_at<const N: usize>(
        &self,
        version: u64,
        first: usize,
        values: [Value; N],
    ) -> Result<(), [Value; N]> {
        let mut data = self.0.write();
        if data.version != version || first + N > data.map.len() {
            return Err(values);
        }
        for (i, value) in values.into_iter().enumerate() {
            if let Some(slot) = data.map.slot_at_mut(first + i) {
                *slot = Slot { value, readonly: false };
            }
        }
        Ok(())
    }

    /// Removes a member. Returns the removed value.
    pub fn remove(&self, key: &str) -> Result<Option<Value>, ReadOnlyError> {
        let mut data = self.0.write();
        if data.readonly {
            return Err(ReadOnlyError);
        }
        let removed = data.map.shift_remove(key).map(|s| s.value);
        if removed.is_some() {
            data.version += 1;
            self.0.touch();
        }
        Ok(removed)
    }

    /// Changes the read-only flag of one member (`readonly x`).
    pub fn set_member_readonly(&self, key: &str, readonly: bool) {
        let mut data = self.0.write();
        if let Some(slot) = data.map.get_mut(key) {
            slot.readonly = readonly;
        } else if readonly {
            data.map.insert(key.into(), Slot { value: Value::Null, readonly });
            data.version += 1;
            self.0.touch();
        }
    }

    /// Whether the whole object is read-only.
    pub fn is_readonly(&self) -> bool {
        self.0.read().readonly
    }

    /// Makes the whole object read-only (or writable). A sealed object
    /// stays read-only.
    pub fn set_readonly(&self, readonly: bool) {
        let mut data = self.0.write();
        if !self.0.is_sealed() {
            data.readonly = readonly;
        }
    }

    /// Whether the object is sealed (see [`Value::seal`]).
    pub fn is_sealed(&self) -> bool {
        self.0.is_sealed()
    }

    fn seal_one(&self) -> bool {
        self.0.seal(|d| d.readonly = true)
    }

    /// Seals this object alone (see [`Value::seal`]): its members stay as
    /// they are, collections included.
    pub(crate) fn seal_shallow(&self) {
        self.seal_one();
    }

    /// Makes this object read-only and queues its collections on `stack`
    /// (one step of [`Value::freeze`]). Nothing when it already was.
    fn freeze_one(&self, stack: &mut Vec<Value>) {
        if self.0.is_sealed() {
            return;
        }
        let mut data = self.0.write();
        if data.readonly {
            return;
        }
        data.readonly = true;
        stack.extend(data.map.values().map(|s| &s.value).filter(|v| v.is_collection()).cloned());
    }

    /// A number that changes whenever a member is added or removed, read
    /// without taking the lock.
    #[inline]
    pub(crate) fn stamp(&self) -> u64 {
        self.0.stamp.load(Ordering::Acquire)
    }

    /// A member of a sealed object, borrowed without a lock: `None` when
    /// the object is not sealed, `Some(None)` when it has no such member.
    #[inline]
    pub fn sealed_get(&self, key: &str) -> Option<Option<&Value>> {
        self.0.sealed().map(|d| d.map.get(key).map(|slot| &slot.value))
    }

    /// Looks names up with a faster, unseeded hash, for an object whose
    /// names the host chose and no template can add to: the builtins and
    /// their namespaces. Never for host data, whose names may come from
    /// outside (hash flooding). Adding a name later moves the object back
    /// to the seeded hash, so this only costs speed if misused.
    #[doc(hidden)]
    pub fn seal_trusted_names(&self) {
        self.0.write().map.freeze();
    }

    /// Removes all members, ignoring read-only flags.
    pub fn clear(&self) {
        let mut data = self.0.write();
        data.map = Members::default();
        data.version += 1;
        self.0.touch();
    }

    /// `true` when this handle is the sole owner of an unsealed object (safe
    /// to recycle in a per-render pool).
    #[inline]
    pub(crate) fn is_unique(&self) -> bool {
        !self.0.is_sealed() && Arc::strong_count(&self.0) == 1 && Arc::weak_count(&self.0) == 0
    }

    /// Resets a uniquely-owned object for reuse in a per-render pool, keeping
    /// its small-vector capacity so the next function call allocates nothing.
    pub(crate) fn clear_for_reuse(&self) {
        let mut data = self.0.write();
        match &mut data.map {
            Members::Small(v) => v.clear(),
            _ => data.map = Members::default(),
        }
        data.readonly = false;
        data.version = 0;
        self.0.stamp.store(0, Ordering::Release);
    }

    /// Modification counter: changes when a member is added or removed,
    /// not when a member's value is replaced. A `for` loop over the object
    /// fails when it moves, like enumerating a .NET `Dictionary`.
    pub fn version(&self) -> u64 {
        self.0.read().version
    }

    /// The member at `index` in insertion order.
    pub fn entry_at(&self, index: usize) -> Option<(Arc<str>, Value)> {
        self.0.read().map.get_index(index).map(|(k, s)| (k.clone(), s.value.clone()))
    }

    /// Member names in order.
    pub fn keys(&self) -> Vec<Arc<str>> {
        self.0.read().map.keys().cloned().collect()
    }

    /// Member values in order.
    pub fn values(&self) -> Vec<Value> {
        self.0.read().map.values().map(|s| s.value.clone()).collect()
    }

    /// Members in order.
    pub fn entries(&self) -> Vec<(Arc<str>, Value)> {
        self.0.read().map.iter().map(|(k, s)| (k.clone(), s.value.clone())).collect()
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
        let data = self.0.read();
        Object(Arc::new(Storage::new(ObjectData { map: data.map.clone(), pair: data.pair, ..ObjectData::default() })))
    }

    /// Replaces the value of an existing member, keeping its read-only flag
    /// (adds a writable member when missing). Ignores object read-only.
    pub fn replace_keeping_flags(&self, key: &str, value: Value) {
        let mut data = self.0.write();
        match data.map.get_mut(key) {
            Some(slot) => slot.value = value,
            None => {
                data.map.insert(key.into(), Slot { value, readonly: false });
                data.version += 1;
                self.0.touch();
            }
        }
    }

    /// Copies every member of `other` into `self` (`import`). Members that
    /// are read-only in `self` are skipped; read-only flags are copied.
    pub fn import(&self, other: &Object) {
        if self.ptr_eq(other) {
            return;
        }
        let slots: Vec<(Arc<str>, Slot)> = other.0.read().map.iter().map(|(k, s)| (k.clone(), s.clone())).collect();
        let mut data = self.0.write();
        for (k, slot) in slots {
            // Members that are read-only here are kept (reference behavior);
            // the read-only flag of imported members is copied.
            if data.map.get(&k).is_some_and(|s| s.readonly) {
                continue;
            }
            if data.map.insert(k, slot).is_none() {
                data.version += 1;
                self.0.touch();
            }
        }
    }

    pub(crate) fn weak(&self) -> WeakCollection {
        WeakCollection::Object(Arc::downgrade(&self.0))
    }

    pub(crate) fn force_clear(&self) {
        let mut data = self.0.write();
        data.map = Members::default();
        data.version += 1;
        self.0.touch();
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
    Array(std::sync::Weak<Storage<ArrayData>>),
    Object(std::sync::Weak<Storage<ObjectData>>),
}

impl WeakCollection {
    pub(crate) fn upgrade(&self) -> Option<Value> {
        match self {
            WeakCollection::Array(w) => w.upgrade().map(|a| Value::Array(Array(a))),
            WeakCollection::Object(w) => w.upgrade().map(|o| Value::Object(Object(o))),
        }
    }

    /// Whether the collection still exists.
    pub(crate) fn is_alive(&self) -> bool {
        match self {
            WeakCollection::Array(w) => w.strong_count() > 0,
            WeakCollection::Object(w) => w.strong_count() > 0,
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

#[cfg(test)]
mod tests {
    use super::*;

    fn names(o: &Object) -> Vec<String> {
        o.keys().iter().map(|k| k.to_string()).collect()
    }

    #[test]
    fn small_and_large_objects_keep_order_and_versions() {
        let o = Object::new();
        for i in 0..SMALL_OBJECT {
            o.insert(format!("k{i}"), i);
        }
        assert_eq!(o.version(), SMALL_OBJECT as u64);
        // replacing a value keeps the order and the version
        o.insert("k0", "zero");
        assert_eq!(o.version(), SMALL_OBJECT as u64);
        assert_eq!(o.get("k0").and_then(|v| v.as_str().map(str::to_owned)).as_deref(), Some("zero"));
        // one more member moves to the map, in the same order
        let before = names(&o);
        o.insert("extra", true);
        let mut expected = before;
        expected.push("extra".into());
        assert_eq!(names(&o), expected);
        assert_eq!(o.len(), SMALL_OBJECT + 1);
        assert!(o.contains_key("k3") && !o.contains_key("missing"));
        assert_eq!(o.entry_at(SMALL_OBJECT).map(|(k, _)| k.to_string()).as_deref(), Some("extra"));
        // removal keeps the others in order, in both forms
        assert!(o.remove("k1").is_ok_and(|v| v.is_some()));
        assert_eq!(names(&o)[1], "k2");
        let small = Object::from_iter([("a", 1), ("b", 2), ("c", 3)]);
        assert!(small.remove("b").is_ok_and(|v| v.is_some()));
        assert_eq!(names(&small), ["a", "c"]);
        assert!(small.remove("b").is_ok_and(|v| v.is_none()));
    }

    fn is_fixed(o: &Object) -> bool {
        matches!(&o.0.read().map, Members::Large(m) if m.hasher().is_fixed())
    }

    #[test]
    fn trusted_names_use_the_fixed_hash_until_a_name_is_added() {
        let o = Object::from_iter((0..40).map(|i| (format!("name{i}"), i)));
        assert!(!is_fixed(&o));
        o.seal_trusted_names();
        assert!(is_fixed(&o));
        // same members, same order, same lookups
        assert_eq!(o.len(), 40);
        assert_eq!(o.entry_at(7).map(|(k, _)| k.to_string()).as_deref(), Some("name7"));
        assert!((0..40).all(|i| o.contains_key(&format!("name{i}"))));
        assert!(!o.contains_key("name40") && o.get("missing").is_none());
        // replacing a value keeps the fixed hash; a new name moves back to the seeded one
        o.insert("name3", "three");
        assert!(is_fixed(&o));
        o.insert("added", true);
        assert!(!is_fixed(&o));
        assert_eq!(o.len(), 41);
        assert_eq!(o.entry_at(40).map(|(k, _)| k.to_string()).as_deref(), Some("added"));
        assert_eq!(o.get("name3").and_then(|v| v.as_str().map(str::to_owned)).as_deref(), Some("three"));
        // read-only alone never picks the fixed hash (host data may have outside names)
        let data = Object::from_iter((0..40).map(|i| (format!("k{i}"), i)));
        data.set_readonly(true);
        assert!(!is_fixed(&data));
    }

    #[test]
    fn the_fixed_hash_spreads_names() {
        use std::hash::{BuildHasher, Hasher};
        let state = NameState(None);
        let hashes: std::collections::HashSet<u64> = (0..10_000)
            .map(|i| {
                let mut h = state.build_hasher();
                h.write(format!("member_{i}").as_bytes());
                h.write_u8(0xff);
                h.finish()
            })
            .collect();
        assert_eq!(hashes.len(), 10_000);
        // names that differ only in length (zero padding) still differ
        let one = |b: &[u8]| {
            let mut h = state.build_hasher();
            h.write(b);
            h.finish()
        };
        assert_ne!(one(b"ab"), one(b"ab\0"));
    }

    #[test]
    fn read_only_members_hold_in_both_forms() {
        for size in [2, SMALL_OBJECT * 2] {
            let o = Object::with_capacity(size);
            for i in 0..size {
                o.insert(format!("k{i}"), i);
            }
            o.set_member_readonly("k1", true);
            assert!(o.set("k1", Value::from(9)).is_err());
            assert!(!o.can_write("k1") && o.can_write("k0"));
            let copy = o.shallow_clone();
            assert!(copy.set("k1", Value::from(9)).is_err());
            assert_eq!(copy.len(), size);
        }
    }
}

#[cfg(test)]
mod set_shared_tests {
    use super::*;

    #[test]
    fn set_shared_clones_the_key_only_on_insert() {
        let key: Arc<str> = Arc::from("x");
        let object = Object::new();
        object.set_shared(&key, Value::from(1), false).unwrap();
        assert_eq!(Arc::strong_count(&key), 2);
        for i in 2..10 {
            object.set_shared(&key, Value::from(i), false).unwrap();
        }
        assert_eq!(Arc::strong_count(&key), 2, "updates must not touch the shared count");
        assert!(matches!(object.get("x"), Some(Value::Int(9))));
        object.set_readonly(true);
        assert!(object.set_shared(&key, Value::Null, false).is_err());
    }

    /// Host models are frozen on every render entry point and their names
    /// can come from outside, so freezing must keep the seeded hash
    /// (ADR 0020).
    #[test]
    fn freezing_host_data_keeps_the_seeded_hash() {
        let inner = Object::from_iter((0..40).map(|i| (format!("k{i}"), i)));
        let outer = Object::from_iter((0..40).map(|i| (format!("o{i}"), i)));
        outer.insert("inner", Value::Object(inner.clone()));
        Value::Object(outer.clone()).freeze();
        for object in [&outer, &inner] {
            assert!(matches!(&object.0.read().map, Members::Large(m) if !m.hasher().is_fixed()));
        }
    }
}
