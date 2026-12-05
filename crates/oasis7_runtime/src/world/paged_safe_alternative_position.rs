//! Borrowed GeoPos input. The original derive remains the sole field/schema authority.
use serde::de::{DeserializeSeed, IntoDeserializer, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};
use serde_json::Value;

type Error = serde_json::Error;
pub(super) fn decode(value: &Value) -> Result<oasis7_agent_api::world_action::GeoPos, Error> {
    oasis7_agent_api::world_action::GeoPos::deserialize(Position(value))
}
struct Position<'a>(&'a Value);
impl<'de> Deserializer<'de> for Position<'de> {
    type Error = Error;
    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        self.0.deserialize_any(visitor)
    }
    fn deserialize_struct<V: Visitor<'de>>(
        self,
        name: &'static str,
        fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Error> {
        match self.0 {
            Value::Object(map) => visitor.visit_map(Fields {
                iter: map.iter(),
                value: None,
            }),
            Value::Array(rows) => {
                let mut coordinates = Coordinates(rows.iter());
                let value = visitor.visit_seq(&mut coordinates)?;
                if coordinates.0.len() != 0 {
                    return Err(serde::de::Error::invalid_length(
                        rows.len(),
                        &"fewer elements in array",
                    ));
                }
                Ok(value)
            }
            value => value.deserialize_struct(name, fields, visitor),
        }
    }
    serde::forward_to_deserialize_any! { bool i8 i16 i32 i64 u8 u16 u32 u64 f32 f64 char str string bytes byte_buf option unit unit_struct newtype_struct seq tuple tuple_struct map enum identifier ignored_any }
}
struct Fields<'a> {
    iter: serde_json::map::Iter<'a>,
    value: Option<&'a Value>,
}
impl<'de> MapAccess<'de> for Fields<'de> {
    type Error = Error;
    fn next_key_seed<K: DeserializeSeed<'de>>(
        &mut self,
        seed: K,
    ) -> Result<Option<K::Value>, Error> {
        match self.iter.next() {
            Some((key, value)) => {
                self.value = Some(value);
                seed.deserialize(key.as_str().into_deserializer()).map(Some)
            }
            None => Ok(None),
        }
    }
    fn next_value_seed<V: DeserializeSeed<'de>>(&mut self, seed: V) -> Result<V::Value, Error> {
        seed.deserialize(Coordinate(self.value.take().expect("value follows key")))
    }
    fn size_hint(&self) -> Option<usize> {
        Some(self.iter.len())
    }
}
struct Coordinates<'a>(std::slice::Iter<'a, Value>);
impl<'de> SeqAccess<'de> for Coordinates<'de> {
    type Error = Error;
    fn next_element_seed<T: DeserializeSeed<'de>>(
        &mut self,
        seed: T,
    ) -> Result<Option<T::Value>, Error> {
        self.0
            .next()
            .map(|value| seed.deserialize(Coordinate(value)))
            .transpose()
    }
    fn size_hint(&self) -> Option<usize> {
        Some(self.0.len())
    }
}
struct Coordinate<'a>(&'a Value);
impl<'de> Deserializer<'de> for Coordinate<'de> {
    type Error = Error;
    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        // Both original untagged variants reject every non-number Content with
        // the same final static error. Do not construct that discarded graph.
        match self.0 {
            Value::Number(_) => self.0.deserialize_any(visitor),
            _ => visitor.visit_unit(),
        }
    }
    fn deserialize_ignored_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        visitor.visit_unit()
    }
    serde::forward_to_deserialize_any! { bool i8 i16 i32 i64 u8 u16 u32 u64 f32 f64 char str string bytes byte_buf option unit unit_struct newtype_struct seq tuple tuple_struct map struct enum identifier }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn borrowed_position_matches_original_numeric_and_error_domain() {
        let coordinates = [
            serde_json::json!(0),
            serde_json::json!(-0.0),
            serde_json::json!(1.0),
            serde_json::json!(1.5),
            serde_json::json!(i64::MIN),
            serde_json::json!(u64::MAX),
            serde_json::json!(1e300),
            serde_json::json!(-1e300),
            serde_json::json!(null),
            serde_json::json!([1, {"nested": [2,3]}]),
            serde_json::json!({"nested": [1,2]}),
            serde_json::json!("x".repeat(65536)),
            serde_json::json!("\u{1}".repeat(65536)),
            serde_json::json!(true),
        ];
        let check = |value: Value| {
            let old =
                serde_json::from_value::<oasis7_agent_api::world_action::GeoPos>(value.clone());
            let new = decode(&value);
            match (old, new) {
                (Ok(old), Ok(new)) => assert_eq!(old, new),
                (Err(old), Err(new)) => assert_eq!(old.to_string(), new.to_string(), "{value}"),
                (old, new) => panic!("domain differs: {old:?} vs {new:?}"),
            }
        };
        for coordinate in coordinates {
            check(
                serde_json::json!({"x_cm": coordinate, "y_cm": 0, "z_cm": 0, "unknown": {"huge": [1,2,3]}}),
            );
            check(serde_json::json!([coordinate, 0, 0]));
        }
        for value in [
            serde_json::json!({}),
            serde_json::json!({"x_cm":1}),
            serde_json::json!([]),
            serde_json::json!([1, 2, 3, 4]),
            serde_json::json!(null),
            serde_json::json!("x".repeat(65536)),
            serde_json::json!(17),
            serde_json::json!("\u{1}".repeat(65536)),
        ] {
            check(value);
        }
    }
}
