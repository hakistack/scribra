//! Helpers to enumerate list-like values.

use crate::value::Value;

/// Items of an array or range (empty for anything else).
///
/// This materializes the whole sequence: prefer [`list_values`], which
/// produces range values on demand.
pub fn list_items(value: &Value) -> Vec<Value> {
    list_values(value).collect()
}

/// Lazily iterates the items of an array or range (nothing for anything
/// else). Arrays are snapshotted; range values are computed on demand.
pub fn list_values(value: &Value) -> Box<dyn Iterator<Item = Value> + Send> {
    match value {
        Value::Array(a) => Box::new(a.to_vec().into_iter()),
        Value::Range(r) => Box::new(r.clone().into_values()),
        _ => Box::new(std::iter::empty()),
    }
}

/// Length of an array or range.
pub fn list_len(value: &Value) -> Option<usize> {
    match value {
        Value::Array(a) => Some(a.len()),
        Value::Range(r) => Some(r.len()),
        _ => None,
    }
}

/// Item `index` of an array or range.
pub fn list_get(value: &Value, index: usize) -> Option<Value> {
    match value {
        Value::Array(a) => a.get(index),
        Value::Range(r) => r.get(index),
        _ => None,
    }
}
