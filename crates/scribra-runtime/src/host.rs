//! Host data read in place (ADR 0024): objects and arrays whose members and
//! items stay in the host's own structures and are read when a template
//! asks for them, instead of being converted into [`Value`]s before every
//! render.
//!
//! The host implements [`HostData`] over data it owns behind an `Arc` and
//! numbers the objects and arrays in it ("nodes"). [`Object::host`] and
//! [`Array::host`] wrap a node as an ordinary [`Value::Object`] or
//! [`Value::Array`]:
//!
//! - reading a member (`row.name`) or looping over an array (`for row in
//!   rows`) asks the host for that member or item only;
//! - anything else (printing the object, `object.keys`, indexing, sorting,
//!   JSON, ...) first converts the node once into a sealed collection (its
//!   child nodes stay host collections) and then behaves exactly as for
//!   converted data.
//!
//! Host collections are sealed (read-only, see [`Value::seal`]).
//!
//! [`Object::host`]: crate::Object::host
//! [`Array::host`]: crate::Array::host

use std::sync::Arc;

use crate::value::Value;

/// Data a host lends to templates without converting it. Nodes are numbers
/// the host chooses: each is an object (read with [`Self::member`] and
/// [`Self::keys`]) or an array (read with [`Self::len`] and
/// [`Self::item`]). The methods of the other kind are never called for a
/// node.
///
/// The methods run while a template renders, possibly on several threads at
/// once: they must be quick, must not block, and must give the same answer
/// every time for the same node (the data is read-only for templates).
pub trait HostData: Send + Sync + 'static {
    /// Member `name` of object `node`, or `None` when it has none.
    fn member(&self, node: u32, name: &str) -> Option<HostValue>;

    /// The member names of object `node`, in order.
    fn keys(&self, node: u32) -> Vec<Arc<str>>;

    /// The number of items of array `node`.
    fn len(&self, node: u32) -> usize;

    /// Item `index` of array `node` (`index < len`).
    fn item(&self, node: u32, index: usize) -> Option<HostValue>;
}

/// A member or item of [`HostData`].
#[derive(Clone, Debug)]
pub enum HostValue {
    /// A value. Arrays and objects in it are sealed when read.
    Value(Value),
    /// Another object node of the same data.
    Object(u32),
    /// Another array node of the same data.
    Array(u32),
}

impl<T: Into<Value>> From<T> for HostValue {
    fn from(value: T) -> Self {
        HostValue::Value(value.into())
    }
}
