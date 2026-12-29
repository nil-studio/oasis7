use super::*;

impl Read for Seed<u128> {
    type Value = u128;
    fn read(input: Input<'_>) -> Result<Self::Value> {
        let scan_bytes = input.value.as_str().map_or(0, str::len);
        input.work(1, scan_bytes)?;
        leaf::<oasis7_agent_api::decimal_u128_wire::DecimalU128Wire>(input).map(|wrapped| wrapped.0)
    }
    fn owned_string(value: String) -> Result<Self::Value> {
        oasis7_agent_api::decimal_u128_wire::DecimalU128Wire::deserialize(
            de::value::StringDeserializer::<Error>::new(value),
        )
        .map(|wrapped| wrapped.0)
    }
}
// DecimalU64/U128 original Deserialize owns its input String and formats the
// parsed integer once more for canonical-spelling comparison in a temporary phase.
fn read_decimal_wire<T: for<'de> Deserialize<'de>>(
    input: Input<'_>,
    max_digits: usize,
) -> Result<T> {
    if input.policy.is_none() {
        return leaf::<T>(input);
    }
    let length = input.value.as_str().map_or(0, str::len);
    input.work(
        length
            .checked_mul(2)
            .and_then(|n| n.checked_add(32))
            .ok_or_else(|| input.overflow())?,
        length
            .checked_mul(4)
            .and_then(|n| n.checked_add(max_digits))
            .ok_or_else(|| input.overflow())?,
    )?;
    let temporary = input.temporary(
        length
            .checked_add(max_digits)
            .ok_or_else(|| input.overflow())?,
    )?;
    let value = leaf::<T>(input)?;
    drop(temporary);
    Ok(value)
}

macro_rules! decimal_wire_read {
    ($ty:ty, $digits:expr) => {
        impl Read for Seed<$ty> {
            type Value = $ty;
            fn read(input: Input<'_>) -> Result<Self::Value> {
                read_decimal_wire(input, $digits)
            }
            fn owned_string(value: String) -> Result<Self::Value> {
                Self::Value::deserialize(de::value::StringDeserializer::<Error>::new(value))
            }
        }
    };
}
decimal_wire_read!(oasis7_agent_api::game::DecimalU64, 20);
decimal_wire_read!(oasis7_agent_api::game::DecimalU128, 39);
impl Read for Seed<String> {
    type Value = String;
    fn read(input: Input<'_>) -> Result<String> {
        input.work(1, input.value.as_str().map_or(0, str::len))?;
        if let Value::String(v) = input.value {
            input.owned(v.len())?;
        }
        leaf::<String>(input)
    }
    fn owned_string(value: String) -> Result<String> {
        Ok(value)
    }
}
impl Read for Seed<serde_json::Value> {
    type Value = Value;
    fn read(input: Input<'_>) -> Result<Value> {
        match input.policy {
            Some(policy) => policy.json(input),
            None => leaf::<Value>(input),
        }
    }
    fn owned_string(value: String) -> Result<Value> {
        Ok(Value::String(value))
    }
}
impl Read for Seed<oasis7_agent_api::world_action::MaterialLedgerId> {
    type Value = oasis7_agent_api::world_action::MaterialLedgerId;
    fn read(input: Input<'_>) -> Result<Self::Value> {
        if input.policy.is_none() {
            return leaf::<Self::Value>(input);
        }
        let phase_bytes = if let Value::String(v) = input.value {
            input.work(8, v.len().checked_mul(6).ok_or_else(|| input.overflow())?)?;
            v.len().checked_mul(2).ok_or_else(|| input.overflow())?
        } else {
            input.work(1, 0)?;
            0
        };
        let mut phase = input.temporary(phase_bytes)?;
        let value = leaf::<Self::Value>(input)?;
        // The original parser is the only authority for prefix, whitespace,
        // errors and accepted variants. Inspect its real owned result only.
        use oasis7_agent_api::world_action::MaterialLedgerId;
        let retained = match &value {
            MaterialLedgerId::World => 0,
            MaterialLedgerId::Agent(s)
            | MaterialLedgerId::Site(s)
            | MaterialLedgerId::Factory(s) => s.capacity(),
        };
        if let Some(fee) = &mut phase {
            input.retain_temporary(fee, retained)?;
        }
        drop(phase);
        Ok(value)
    }
    fn owned_string(value: String) -> Result<Self::Value> {
        Self::Value::deserialize(de::value::StringDeserializer::<Error>::new(value))
    }
}
impl<T> Read for Seed<Option<T>>
where
    Seed<T>: Read<Value = T>,
{
    type Value = Option<T>;
    fn read(input: Input<'_>) -> Result<Self::Value> {
        if input.value.is_null() {
            Ok(None)
        } else {
            <Seed<T> as Read>::read(input).map(Some)
        }
    }
}
impl<T> Read for Seed<Box<T>>
where
    Seed<T>: Read<Value = T>,
{
    type Value = Box<T>;
    fn read(input: Input<'_>) -> Result<Self::Value> {
        input.owned(std::mem::size_of::<T>())?;
        <Seed<T> as Read>::read(input).map(Box::new)
    }
}
impl<T> Read for Seed<Vec<T>>
where
    Seed<T>: Read<Value = T>,
{
    type Value = Vec<T>;
    fn read(input: Input<'_>) -> Result<Self::Value> {
        match input.value {
            Value::Array(values) if input.policy.is_some() => {
                input.list::<T>(values.len())?;
                let mut out = Vec::with_capacity(values.len());
                for value in values {
                    out.push(<Seed<T> as Read>::read(input.child(value))?);
                }
                Ok(out)
            }
            Value::Array(values) => values
                .iter()
                .map(|v| <Seed<T> as Read>::read(input.child(v)))
                .collect(),
            _ => Err(invalid(input, "a sequence")),
        }
    }
}
impl<T: Ord> Read for Seed<BTreeSet<T>>
where
    Seed<T>: Read<Value = T>,
{
    type Value = BTreeSet<T>;
    fn read(input: Input<'_>) -> Result<Self::Value> {
        match input.value {
            Value::Array(values) if input.policy.is_some() => {
                input.work(values.len().saturating_add(1), 0)?;
                let mut out = BTreeSet::new();
                for value in values {
                    input.compare_tree_key(value, values.len())?;
                    let mark = input.mark();
                    let candidate = <Seed<T> as Read>::read(input.child(value))?;
                    if out.contains(&candidate) {
                        drop(candidate);
                        input.refund_since(mark)?;
                    } else {
                        input.tree_growth::<T, ()>(out.len(), out.len() + 1)?;
                        out.insert(candidate);
                    }
                }
                Ok(out)
            }
            Value::Array(values) => values
                .iter()
                .map(|v| <Seed<T> as Read>::read(input.child(v)))
                .collect(),
            _ => Err(invalid(input, "a sequence")),
        }
    }
}
impl<T, const N: usize> Read for Seed<[T; N]>
where
    Seed<T>: Read<Value = T>,
{
    type Value = [T; N];
    fn read(input: Input<'_>) -> Result<Self::Value> {
        let Value::Array(values) = input.value else {
            return Err(invalid(input, &format!("an array of length {N}")));
        };
        let temporary = input.temporary_list::<T>(N)?;
        let mut out = Vec::with_capacity(N);
        for i in 0..N {
            let Some(v) = values.get(i) else {
                return Err(Error::invalid_length(
                    i,
                    &Expected(&format!("an array of length {N}")),
                ));
            };
            out.push(<Seed<T> as Read>::read(input.child(v))?);
        }
        if values.len() > N {
            return Err(extra_sequence(input, values.len(), N));
        }
        let value = out.try_into().ok().unwrap();
        // try_into has physically deallocated the temporary Vec backing.
        drop(temporary);
        Ok(value)
    }
}
