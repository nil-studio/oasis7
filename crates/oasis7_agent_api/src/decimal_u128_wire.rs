//! Stack-only canonical decimal `u128` serde wire helpers for `decimals = 9`
//! OC token amounts (`#10866`).
use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

/// Format a `u128` as canonical decimal ASCII into `buf` without heap allocation.
// dark: #10866
#[inline]
pub fn format_decimal_u128_stack(mut value: u128, buf: &mut [u8; 39]) -> &str {
    let mut start = buf.len();
    loop {
        start -= 1;
        buf[start] = b'0' + (value % 10) as u8;
        value /= 10;
        if value == 0 {
            break;
        }
    }
    std::str::from_utf8(&buf[start..]).expect("decimal u128 ascii")
}

/// Stack-only canonical decimal / unsigned integer `u128` wire wrapper shared
/// by `#[serde(with = "...")]` and `rule_json_reader`.
// dark: #10866
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DecimalU128Wire(pub u128);

impl Serialize for DecimalU128Wire {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut digits = [0u8; 39];
        serializer.serialize_str(format_decimal_u128_stack(self.0, &mut digits))
    }
}

impl<'de> Deserialize<'de> for DecimalU128Wire {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct DecimalU128WireVisitor;

        impl de::Visitor<'_> for DecimalU128WireVisitor {
            type Value = DecimalU128Wire;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a canonical decimal u128 string or non-negative integer")
            }

            fn visit_u64<E: de::Error>(self, value: u64) -> Result<Self::Value, E> {
                Ok(DecimalU128Wire(u128::from(value)))
            }

            fn visit_u128<E: de::Error>(self, value: u128) -> Result<Self::Value, E> {
                Ok(DecimalU128Wire(value))
            }

            fn visit_i64<E: de::Error>(self, value: i64) -> Result<Self::Value, E> {
                match u128::try_from(value) {
                    Ok(v) => Ok(DecimalU128Wire(v)),
                    Err(_) => Err(E::custom("negative integer is not valid for u128 amount")),
                }
            }

            fn visit_i128<E: de::Error>(self, value: i128) -> Result<Self::Value, E> {
                match u128::try_from(value) {
                    Ok(v) => Ok(DecimalU128Wire(v)),
                    Err(_) => Err(E::custom("negative integer is not valid for u128 amount")),
                }
            }

            fn visit_str<E: de::Error>(self, value: &str) -> Result<Self::Value, E> {
                if value.is_empty()
                    || !value.bytes().all(|b| b.is_ascii_digit())
                    || (value.len() > 1 && value.starts_with('0'))
                {
                    return Err(E::custom("expected canonical decimal u128 string"));
                }
                match value.parse::<u128>() {
                    Ok(v) => Ok(DecimalU128Wire(v)),
                    Err(_) => Err(E::custom("decimal u128 overflow")),
                }
            }
        }

        deserializer.deserialize_any(DecimalU128WireVisitor)
    }
}

// dark: #10866
pub fn serialize<S: Serializer>(value: &u128, serializer: S) -> Result<S::Ok, S::Error> {
    let mut digits = [0u8; 39];
    serializer.serialize_str(format_decimal_u128_stack(*value, &mut digits))
}

// dark: #10866
pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u128, D::Error> {
    DecimalU128Wire::deserialize(deserializer).map(|wrapped| wrapped.0)
}

pub mod ref_wire {
    use super::{Serializer, format_decimal_u128_stack};

    // dark: #10866
    pub fn serialize<S: Serializer>(value: &&u128, serializer: S) -> Result<S::Ok, S::Error> {
        let mut digits = [0u8; 39];
        serializer.serialize_str(format_decimal_u128_stack(**value, &mut digits))
    }
}

pub mod option {
    use super::{
        DecimalU128Wire, Deserialize, Deserializer, Serialize, Serializer,
        format_decimal_u128_stack,
    };

    // dark: #10866
    pub fn serialize<S: Serializer>(
        value: &Option<u128>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        match value {
            Some(v) => {
                let mut digits = [0u8; 39];
                serializer.serialize_some(format_decimal_u128_stack(*v, &mut digits))
            }
            None => Option::<&str>::None.serialize(serializer),
        }
    }

    // dark: #10866
    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<u128>, D::Error> {
        Option::<DecimalU128Wire>::deserialize(deserializer).map(|opt| opt.map(|wrapped| wrapped.0))
    }
}

pub mod option_ref {
    use super::{Serialize, Serializer, format_decimal_u128_stack};

    // dark: #10866
    pub fn serialize<S: Serializer>(
        value: &&Option<u128>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        match **value {
            Some(v) => {
                let mut digits = [0u8; 39];
                serializer.serialize_some(format_decimal_u128_stack(v, &mut digits))
            }
            None => Option::<&str>::None.serialize(serializer),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
    struct Sample {
        #[serde(with = "super")]
        amount: u128,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            with = "super::option"
        )]
        max_fee: Option<u128>,
    }

    #[test]
    fn decimal_u128_wire_roundtrips_large_strings_and_legacy_numbers() {
        let sample = Sample {
            amount: 10_000_000_000_000_000_000_u128,
            max_fee: Some(u128::MAX),
        };
        let json = serde_json::to_value(&sample).unwrap();
        assert_eq!(json["amount"], serde_json::json!("10000000000000000000"));
        assert_eq!(
            json["max_fee"],
            serde_json::json!("340282366920938463463374607431768211455")
        );
        assert_eq!(serde_json::from_value::<Sample>(json).unwrap(), sample);

        let cbor = serde_cbor::to_vec(&sample).unwrap();
        assert_eq!(serde_cbor::from_slice::<Sample>(&cbor).unwrap(), sample);

        let legacy: Sample =
            serde_json::from_value(serde_json::json!({"amount": 325, "max_fee": 5})).unwrap();
        assert_eq!(
            legacy,
            Sample {
                amount: 325,
                max_fee: Some(5)
            }
        );
    }
}
