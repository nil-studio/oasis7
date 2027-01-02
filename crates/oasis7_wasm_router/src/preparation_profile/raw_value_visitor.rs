use super::super::generated::{VecMode, VecProfile, vec_profile};
use super::{NUMBER_TOKEN, RAW_VALUE_TOKEN, RawTextSeed, State, next_depth};
use serde::de::{self, DeserializeSeed, Error as _, MapAccess, SeqAccess, Visitor};
use serde_json::Value as JsonValue;
use std::fmt;
use std::mem::size_of;

pub(super) struct ValueSeed<'s, 'a, E, F, S, G> {
    pub(super) state: &'s State<'a, E, F, S, G>,
    pub(super) depth: usize,
}
impl<'de, E, F, S, G> DeserializeSeed<'de> for ValueSeed<'_, '_, E, F, S, G>
where
    F: FnMut(u64, u64, usize) -> Result<(), E>,
    S: FnMut(usize) -> Result<G, E>,
{
    type Value = ();
    fn deserialize<D>(self, deserializer: D) -> Result<(), D::Error>
    where
        D: de::Deserializer<'de>,
    {
        self.state
            .charge(1, 0, self.depth)
            .map_err(|_| de::Error::custom("raw profile control"))?;
        deserializer.deserialize_any(ValueVisitor {
            state: self.state,
            depth: self.depth,
        })
    }
}

struct ValueVisitor<'s, 'a, E, F, S, G> {
    state: &'s State<'a, E, F, S, G>,
    depth: usize,
}
impl<'de, E, F, S, G> Visitor<'de> for ValueVisitor<'_, '_, E, F, S, G>
where
    F: FnMut(u64, u64, usize) -> Result<(), E>,
    S: FnMut(usize) -> Result<G, E>,
{
    type Value = ();
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("JSON value")
    }
    fn visit_unit<A: de::Error>(self) -> Result<(), A> {
        self.add_scalar::<A>()
    }
    fn visit_bool<A: de::Error>(self, _: bool) -> Result<(), A> {
        self.add_scalar::<A>()
    }
    fn visit_i64<A: de::Error>(self, _: i64) -> Result<(), A> {
        self.add_scalar::<A>()
    }
    fn visit_u64<A: de::Error>(self, _: u64) -> Result<(), A> {
        self.add_scalar::<A>()
    }
    fn visit_i128<A: de::Error>(self, _: i128) -> Result<(), A> {
        self.add_scalar::<A>()
    }
    fn visit_u128<A: de::Error>(self, _: u128) -> Result<(), A> {
        self.add_scalar::<A>()
    }
    fn visit_f64<A: de::Error>(self, _: f64) -> Result<(), A> {
        self.add_scalar::<A>()
    }
    fn visit_str<A: de::Error>(self, text: &str) -> Result<(), A> {
        self.add_text_node::<A>(text.len())
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut access: A) -> Result<(), A::Error> {
        let mut len = 0usize;
        let mut previous = VecProfile {
            peak_bytes: 0,
            work_visits: 0,
            work_bytes: 0,
        };
        let mut peak_so_far = 0usize;
        let element_size = size_of::<JsonValue>();
        let child_depth = next_depth::<A::Error>(self.depth)?;
        loop {
            let Some(()) = access.next_element_seed(ValueSeed {
                state: self.state,
                depth: child_depth,
            })?
            else {
                break;
            };
            len = next_depth::<A::Error>(len)?;
            let profile = vec_profile::<JsonValue, E>(len, VecMode::ResultCollect)
                .map_err(|_| A::Error::custom("raw profile arithmetic"))?;
            let added = profile.peak_bytes.saturating_sub(peak_so_far);
            peak_so_far = peak_so_far.max(profile.peak_bytes);
            let added_visits = profile
                .work_visits
                .checked_sub(previous.work_visits)
                .ok_or_else(|| A::Error::custom("raw profile nonmonotone vector"))?;
            let added_work_bytes = profile
                .work_bytes
                .checked_sub(previous.work_bytes)
                .ok_or_else(|| A::Error::custom("raw profile nonmonotone vector"))?;
            previous = profile;
            self.state
                .add_shape::<E>(|shape| {
                    shape.parse_heap = shape.parse_heap.checked_add(added)?;
                    shape.clone_heap = shape.clone_heap.checked_add(element_size)?;
                    shape.future_work_visits =
                        shape.future_work_visits.checked_add(added_visits)?;
                    shape.future_work_bytes =
                        shape.future_work_bytes.checked_add(added_work_bytes)?;
                    Some(())
                })
                .map_err(|_| A::Error::custom("raw profile arithmetic"))?;
        }
        self.add_container_visits::<A::Error>(len)
    }
    fn visit_map<A: MapAccess<'de>>(self, mut access: A) -> Result<(), A::Error> {
        let Some(first) = access.next_key_seed(KeySeed {
            state: self.state,
            depth: self.depth,
        })?
        else {
            return self.add_scalar::<A::Error>();
        };
        if first.raw && self.state.features.raw_value {
            let raw = access.next_value_seed(RawTextSeed {
                state: self.state,
                depth: self.depth,
            })?;
            return if raw.valid {
                Ok(())
            } else {
                Err(A::Error::custom("raw profile nested JSON"))
            };
        }
        if first.number && self.state.features.arbitrary_precision {
            let number = access.next_value_seed(NumberTextSeed {
                state: self.state,
                depth: self.depth,
            })?;
            return self.add_text_node::<A::Error>(number.len);
        }
        let child_depth = next_depth::<A::Error>(self.depth)?;
        let mut entries = 1usize;
        let mut previous_map_bytes = 0usize;
        access.next_value_seed(ValueSeed {
            state: self.state,
            depth: child_depth,
        })?;
        self.add_map::<A::Error>(entries, first.len, &mut previous_map_bytes)?;
        loop {
            let Some((key, ())) = access.next_entry_seed(
                KeySeed {
                    state: self.state,
                    depth: self.depth,
                },
                ValueSeed {
                    state: self.state,
                    depth: child_depth,
                },
            )?
            else {
                break;
            };
            entries = next_depth::<A::Error>(entries)?;
            self.add_map::<A::Error>(entries, key.len, &mut previous_map_bytes)?;
        }
        self.add_container_visits::<A::Error>(entries)
    }
}

impl<E, F, S, G> ValueVisitor<'_, '_, E, F, S, G>
where
    F: FnMut(u64, u64, usize) -> Result<(), E>,
    S: FnMut(usize) -> Result<G, E>,
{
    fn add_scalar<A: de::Error>(self) -> Result<(), A> {
        self.add_container_visits::<A>(0)
    }

    fn add_container_visits<A: de::Error>(self, extra_visits: usize) -> Result<(), A> {
        self.state
            .add_shape::<E>(|shape| {
                shape.value_nodes = shape.value_nodes.checked_add(1)?;
                shape.clone_extra_visits = shape.clone_extra_visits.checked_add(extra_visits)?;
                shape.future_work_visits = shape.future_work_visits.checked_add(1)?;
                Some(())
            })
            .map_err(|_| A::custom("raw profile arithmetic"))
    }

    fn add_text_node<A: de::Error>(self, len: usize) -> Result<(), A> {
        self.state
            .charge(1, len as u64, self.depth)
            .map_err(|_| A::custom("raw profile control"))?;
        self.state
            .add_shape::<E>(|shape| {
                shape.value_nodes = shape.value_nodes.checked_add(1)?;
                shape.parse_heap = shape.parse_heap.checked_add(len)?;
                shape.clone_heap = shape.clone_heap.checked_add(len)?;
                shape.future_work_visits = shape.future_work_visits.checked_add(1)?;
                shape.future_work_bytes = shape.future_work_bytes.checked_add(len as u64)?;
                Some(())
            })
            .map_err(|_| A::custom("raw profile arithmetic"))
    }

    fn add_map<A: de::Error>(
        &self,
        entries: usize,
        key_len: usize,
        previous_map_bytes: &mut usize,
    ) -> Result<(), A> {
        let Some(map_total) = (self.state.map_bytes)(entries) else {
            self.state.map_layout.set(true);
            return Err(A::custom("raw profile map layout"));
        };
        let Some(map_heap) = map_total.checked_sub(*previous_map_bytes) else {
            self.state.overflow.set(true);
            return Err(A::custom("raw profile map layout"));
        };
        *previous_map_bytes = map_total;
        self.state
            .charge(1, key_len as u64, next_depth::<A>(self.depth)?)
            .map_err(|_| A::custom("raw profile control"))?;
        self.state
            .add_shape::<E>(|shape| {
                shape.parse_heap = shape
                    .parse_heap
                    .checked_add(map_heap)?
                    .checked_add(key_len)?;
                shape.clone_heap = shape
                    .clone_heap
                    .checked_add(map_heap)?
                    .checked_add(key_len)?;
                shape.future_work_visits = shape.future_work_visits.checked_add(1)?;
                shape.future_work_bytes = shape
                    .future_work_bytes
                    .checked_add(u64::try_from(map_heap).ok()?)?
                    .checked_add(u64::try_from(key_len).ok()?)?;
                Some(())
            })
            .map_err(|_| A::custom("raw profile arithmetic"))
    }
}

#[derive(Clone, Copy)]
struct KeyInfo {
    len: usize,
    raw: bool,
    number: bool,
}
struct KeySeed<'s, 'a, E, F, S, G> {
    state: &'s State<'a, E, F, S, G>,
    depth: usize,
}
impl<'de, E, F, S, G> DeserializeSeed<'de> for KeySeed<'_, '_, E, F, S, G>
where
    F: FnMut(u64, u64, usize) -> Result<(), E>,
    S: FnMut(usize) -> Result<G, E>,
{
    type Value = KeyInfo;
    fn deserialize<D>(self, deserializer: D) -> Result<KeyInfo, D::Error>
    where
        D: de::Deserializer<'de>,
    {
        self.state
            .charge(1, 0, next_depth::<D::Error>(self.depth)?)
            .map_err(|_| D::Error::custom("raw profile control"))?;
        deserializer.deserialize_str(KeyVisitor)
    }
}
struct KeyVisitor;
impl<'de> Visitor<'de> for KeyVisitor {
    type Value = KeyInfo;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("string map key")
    }
    fn visit_str<E: de::Error>(self, text: &str) -> Result<KeyInfo, E> {
        Ok(KeyInfo {
            len: text.len(),
            raw: text == RAW_VALUE_TOKEN,
            number: text == NUMBER_TOKEN,
        })
    }
}

struct NumberText {
    len: usize,
}
struct NumberTextSeed<'s, 'a, E, F, S, G> {
    state: &'s State<'a, E, F, S, G>,
    depth: usize,
}
impl<'de, E, F, S, G> DeserializeSeed<'de> for NumberTextSeed<'_, '_, E, F, S, G>
where
    F: FnMut(u64, u64, usize) -> Result<(), E>,
    S: FnMut(usize) -> Result<G, E>,
{
    type Value = NumberText;
    fn deserialize<D>(self, deserializer: D) -> Result<NumberText, D::Error>
    where
        D: de::Deserializer<'de>,
    {
        deserializer.deserialize_str(NumberTextVisitor {
            state: self.state,
            depth: self.depth,
        })
    }
}
struct NumberTextVisitor<'s, 'a, E, F, S, G> {
    state: &'s State<'a, E, F, S, G>,
    depth: usize,
}
impl<E, F, S, G> Visitor<'_> for NumberTextVisitor<'_, '_, E, F, S, G>
where
    F: FnMut(u64, u64, usize) -> Result<(), E>,
    S: FnMut(usize) -> Result<G, E>,
{
    type Value = NumberText;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("arbitrary-precision number text")
    }
    fn visit_str<A: de::Error>(self, text: &str) -> Result<NumberText, A> {
        self.state
            .charge(1, text.len() as u64, self.depth)
            .map_err(|_| A::custom("raw profile control"))?;
        Ok(NumberText { len: text.len() })
    }
}
