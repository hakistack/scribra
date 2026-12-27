//! `Serialize`/`Deserialize` for [`Value`] (feature `serde`).
//!
//! Serialization is depth-bounded (cycles become `null` past 128 levels).
//! Deserialized collections are plain (not frozen); numbers map to `Int`
//! when they fit `i64`, then `BigInt` (u64 above `i64::MAX`), then `Double`.

use std::fmt;

use serde::de::{self, MapAccess, SeqAccess, Visitor};
use serde::ser::{SerializeMap, SerializeSeq};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::iter::{list_len, list_values};
use crate::value::{Array, Object, Value};

const MAX_DEPTH: u32 = 128;

struct Bounded<'a>(&'a Value, u32);

impl Serialize for Bounded<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if self.1 > MAX_DEPTH {
            return serializer.serialize_unit();
        }
        match self.0 {
            Value::Null | Value::Empty => serializer.serialize_unit(),
            Value::Bool(b) => serializer.serialize_bool(*b),
            Value::Int(i) => serializer.serialize_i64(*i),
            Value::Long(i) => serializer.serialize_i32(*i),
            Value::DateEnum(e) => serializer.serialize_i32(e.number()),
            Value::BigInt(b) => match i128::try_from(&**b) {
                Ok(i) => serializer.serialize_i128(i),
                Err(_) => serializer.collect_str(b),
            },
            Value::Double(d) => serializer.serialize_f64(*d),
            Value::Float(f) => serializer.serialize_f32(*f),
            Value::Decimal(d) => serializer.collect_str(d),
            Value::String(s) => serializer.serialize_str(s),
            Value::Char(c) => serializer.serialize_char(*c),
            Value::Array(_) | Value::Range(_) => {
                let len = list_len(self.0);
                let mut seq = serializer.serialize_seq(len)?;
                for item in list_values(self.0) {
                    seq.serialize_element(&Bounded(&item, self.1 + 1))?;
                }
                seq.end()
            }
            Value::Object(o) => {
                let entries = o.entries();
                let mut map = serializer.serialize_map(Some(entries.len()))?;
                for (k, v) in &entries {
                    map.serialize_entry(&**k, &Bounded(v, self.1 + 1))?;
                }
                map.end()
            }
            Value::Function(f) => serializer.collect_str(&format_args!("<function {}>", f.name())),
            Value::DateTime(d) => serializer.collect_str(&d.to_iso_string()),
            Value::TimeSpan(t) => serializer.collect_str(t),
        }
    }
}

impl Serialize for Value {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        Bounded(self, 0).serialize(serializer)
    }
}

struct ValueVisitor;

impl<'de> Visitor<'de> for ValueVisitor {
    type Value = Value;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("any value")
    }
    fn visit_bool<E: de::Error>(self, v: bool) -> Result<Value, E> {
        Ok(Value::Bool(v))
    }
    fn visit_i64<E: de::Error>(self, v: i64) -> Result<Value, E> {
        Ok(Value::Int(v))
    }
    fn visit_i128<E: de::Error>(self, v: i128) -> Result<Value, E> {
        Ok(Value::from(v))
    }
    fn visit_u64<E: de::Error>(self, v: u64) -> Result<Value, E> {
        Ok(Value::from(v))
    }
    fn visit_f64<E: de::Error>(self, v: f64) -> Result<Value, E> {
        Ok(Value::Double(v))
    }
    fn visit_str<E: de::Error>(self, v: &str) -> Result<Value, E> {
        Ok(Value::from(v))
    }
    fn visit_string<E: de::Error>(self, v: String) -> Result<Value, E> {
        Ok(Value::from(v))
    }
    fn visit_none<E: de::Error>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }
    fn visit_some<D: Deserializer<'de>>(self, d: D) -> Result<Value, D::Error> {
        Value::deserialize(d)
    }
    fn visit_unit<E: de::Error>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Value, A::Error> {
        let mut items = Vec::with_capacity(seq.size_hint().unwrap_or(0).min(4096));
        while let Some(item) = seq.next_element::<Value>()? {
            items.push(item);
        }
        Ok(Value::Array(Array::from_vec(items)))
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Value, A::Error> {
        let object = Object::new();
        while let Some((k, v)) = map.next_entry::<String, Value>()? {
            object.insert(k, v);
        }
        Ok(Value::Object(object))
    }
}

impl<'de> Deserialize<'de> for Value {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Value, D::Error> {
        deserializer.deserialize_any(ValueVisitor)
    }
}
