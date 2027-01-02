//! Rule-plan V1 wire structures. No authority or execution is conferred by decoding.
//! The compiler separately resolves descriptors, permissions and graph coverage.

use std::fmt;

mod rule_plan_encode;
mod rule_plan_execution_version;
mod rule_plan_result;
pub use rule_plan_encode::*;
pub use rule_plan_execution_version::*;
pub use rule_plan_result::*;

pub type RuleHashV1 = [u8; 32];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleDescriptorRefV1 {
    pub id: String,
    pub version: String,
    pub hash: RuleHashV1,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuleInputRefV1 {
    Source(u64),
    EarlierNode { node: u64, column: u64 },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleNodeV1 {
    pub node_id: String,
    pub system_id: String,
    pub instance_id: String,
    pub module_id: String,
    pub module_version: String,
    pub module_manifest_hash: RuleHashV1,
    pub wasm_hash: RuleHashV1,
    pub interface_version: String,
    pub metering_schedule_hash: RuleHashV1,
    pub schema: RuleDescriptorRefV1,
    pub inputs: Vec<RuleInputRefV1>,
    pub batch_limits: RuleBatchLimitsV1,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleBatchLimitsV1 {
    pub rows: u64,
    pub input_bytes: u64,
    pub request_bytes: u64,
    pub output_bytes: u64,
    pub batches: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleSinkV1 {
    pub adapter: RuleDescriptorRefV1,
    pub inputs: Vec<RuleInputRefV1>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleGroupV1 {
    pub group_id: String,
    pub source: RuleDescriptorRefV1,
    pub max_rows: u64,
    pub nodes: Vec<RuleNodeV1>,
    pub sinks: Vec<RuleSinkV1>,
}

/// Field order is the fixed V1 wire order, not a serde struct/map.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RulePlanLimitsV1 {
    pub groups: u64,
    pub nodes: u64,
    pub edges: u64,
    pub chain: u64,
    pub fanout: u64,
    pub rows: u64,
    pub calls: u64,
    pub input_bytes: u64,
    pub request_bytes: u64,
    pub output_bytes: u64,
    pub fuel: u64,
    pub work: u64,
    pub live_bytes: u64,
    pub original_events: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RulePlanV1 {
    pub limits: RulePlanLimitsV1,
    pub groups: Vec<RuleGroupV1>,
}

/// Host-supplied parse bounds, independent of the untrusted plan's own limits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RuleWireBoundsV1 {
    pub max_bytes: usize,
    pub max_items: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuleWireErrorV1 {
    Bounds,
    Shape,
    NonCanonical,
    Version,
    Trailing,
}

impl fmt::Display for RuleWireErrorV1 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "rule plan wire: {self:?}")
    }
}

impl std::error::Error for RuleWireErrorV1 {}

type Result<T> = std::result::Result<T, RuleWireErrorV1>;

struct Reader<'a> {
    rest: &'a [u8],
    items: usize,
    admit: Option<&'a mut dyn FnMut(usize) -> bool>,
}

impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8], bounds: RuleWireBoundsV1) -> Result<Self> {
        if bytes.len() > bounds.max_bytes {
            return Err(RuleWireErrorV1::Bounds);
        }
        Ok(Self {
            rest: bytes,
            items: bounds.max_items,
            admit: None,
        })
    }

    fn request(&mut self, bytes: usize) -> Result<()> {
        if self.admit.as_mut().is_some_and(|admit| !admit(bytes)) {
            return Err(RuleWireErrorV1::Bounds);
        }
        Ok(())
    }

    fn take(&mut self, count: usize) -> Result<&'a [u8]> {
        let (value, rest) = self
            .rest
            .split_at_checked(count)
            .ok_or(RuleWireErrorV1::Shape)?;
        self.rest = rest;
        Ok(value)
    }

    fn head(&mut self, major: u8) -> Result<u64> {
        self.items = self.items.checked_sub(1).ok_or(RuleWireErrorV1::Bounds)?;
        let initial = self.take(1)?[0];
        if initial >> 5 != major {
            return Err(RuleWireErrorV1::Shape);
        }
        let additional = initial & 31;
        let (width, minimum) = match additional {
            0..=23 => return Ok(u64::from(additional)),
            24 => (1, 24),
            25 => (2, 256),
            26 => (4, 65_536),
            27 => (8, 4_294_967_296),
            _ => return Err(RuleWireErrorV1::NonCanonical),
        };
        let mut value = 0_u64;
        for byte in self.take(width)? {
            value = (value << 8) | u64::from(*byte);
        }
        if value < minimum {
            return Err(RuleWireErrorV1::NonCanonical);
        }
        Ok(value)
    }

    fn null(&mut self) -> Result<()> {
        self.items = self.items.checked_sub(1).ok_or(RuleWireErrorV1::Bounds)?;
        if self.take(1)? == [0xf6] {
            Ok(())
        } else {
            Err(RuleWireErrorV1::Shape)
        }
    }

    fn uint(&mut self) -> Result<u64> {
        self.head(0)
    }

    fn positive(&mut self) -> Result<u64> {
        let value = self.uint()?;
        if value == 0 {
            return Err(RuleWireErrorV1::Shape);
        }
        Ok(value)
    }

    fn length(&mut self, major: u8) -> Result<usize> {
        usize::try_from(self.head(major)?).map_err(|_| RuleWireErrorV1::Bounds)
    }

    fn array(&mut self, expected: usize) -> Result<()> {
        if self.length(4)? != expected {
            return Err(RuleWireErrorV1::Shape);
        }
        Ok(())
    }

    fn list<T>(&mut self, mut decode: impl FnMut(&mut Self) -> Result<T>) -> Result<Vec<T>> {
        let count = self.length(4)?;
        // Every element consumes at least one byte and one item. Reject before reserve.
        if count > self.rest.len() || count > self.items {
            return Err(RuleWireErrorV1::Bounds);
        }
        if self.admit.is_some() {
            self.request(
                count
                    .checked_mul(size_of::<T>())
                    .ok_or(RuleWireErrorV1::Bounds)?,
            )?;
        }
        let mut values = Vec::new();
        values
            .try_reserve_exact(count)
            .map_err(|_| RuleWireErrorV1::Bounds)?;
        if self.admit.is_some() && values.capacity() != count {
            return Err(RuleWireErrorV1::Bounds);
        }
        for index in 0..count {
            // A list of input references can have no nested allocations.
            if self.admit.is_some() && index != 0 && index.is_multiple_of(64) {
                self.request(0)?;
            }
            values.push(decode(self)?);
        }
        Ok(values)
    }

    fn id(&mut self) -> Result<String> {
        let count = self.length(3)?;
        if !(1..=256).contains(&count) {
            return Err(RuleWireErrorV1::Shape);
        }
        let value = std::str::from_utf8(self.take(count)?).map_err(|_| RuleWireErrorV1::Shape)?;
        if self.admit.is_none() {
            return Ok(value.to_owned());
        }
        self.request(count)?;
        let mut text = String::new();
        text.try_reserve_exact(count)
            .map_err(|_| RuleWireErrorV1::Bounds)?;
        if text.capacity() != count {
            return Err(RuleWireErrorV1::Bounds);
        }
        text.push_str(value);
        Ok(text)
    }

    fn hash(&mut self) -> Result<RuleHashV1> {
        if self.length(2)? != 32 {
            return Err(RuleWireErrorV1::Shape);
        }
        self.take(32)?
            .try_into()
            .map_err(|_| RuleWireErrorV1::Shape)
    }

    fn finish(self) -> Result<()> {
        if self.rest.is_empty() {
            Ok(())
        } else {
            Err(RuleWireErrorV1::Trailing)
        }
    }
}

fn descriptor(r: &mut Reader<'_>) -> Result<RuleDescriptorRefV1> {
    r.array(3)?;
    Ok(RuleDescriptorRefV1 {
        id: r.id()?,
        version: r.id()?,
        hash: r.hash()?,
    })
}

fn input_ref(r: &mut Reader<'_>) -> Result<RuleInputRefV1> {
    match (r.length(4)?, r.uint()?) {
        (2, 0) => Ok(RuleInputRefV1::Source(r.uint()?)),
        (3, 1) => Ok(RuleInputRefV1::EarlierNode {
            node: r.uint()?,
            column: r.uint()?,
        }),
        _ => Err(RuleWireErrorV1::Shape),
    }
}

fn batch_limits(r: &mut Reader<'_>) -> Result<RuleBatchLimitsV1> {
    r.array(5)?;
    Ok(RuleBatchLimitsV1 {
        rows: r.positive()?,
        input_bytes: r.positive()?,
        request_bytes: r.positive()?,
        output_bytes: r.positive()?,
        batches: r.positive()?,
    })
}

fn node(r: &mut Reader<'_>) -> Result<RuleNodeV1> {
    r.array(12)?;
    Ok(RuleNodeV1 {
        node_id: r.id()?,
        system_id: r.id()?,
        instance_id: r.id()?,
        module_id: r.id()?,
        module_version: r.id()?,
        module_manifest_hash: r.hash()?,
        wasm_hash: r.hash()?,
        interface_version: r.id()?,
        metering_schedule_hash: r.hash()?,
        schema: descriptor(r)?,
        inputs: r.list(input_ref)?,
        batch_limits: batch_limits(r)?,
    })
}

fn sink(r: &mut Reader<'_>) -> Result<RuleSinkV1> {
    r.array(2)?;
    Ok(RuleSinkV1 {
        adapter: descriptor(r)?,
        inputs: r.list(input_ref)?,
    })
}

fn group(r: &mut Reader<'_>) -> Result<RuleGroupV1> {
    r.array(5)?;
    let group = RuleGroupV1 {
        group_id: r.id()?,
        source: descriptor(r)?,
        max_rows: r.positive()?,
        nodes: r.list(node)?,
        sinks: r.list(sink)?,
    };
    if group.nodes.is_empty() || group.sinks.is_empty() {
        return Err(RuleWireErrorV1::Shape);
    }
    Ok(group)
}

fn limits(r: &mut Reader<'_>) -> Result<RulePlanLimitsV1> {
    r.array(14)?;
    Ok(RulePlanLimitsV1 {
        groups: r.positive()?,
        nodes: r.positive()?,
        edges: r.positive()?,
        chain: r.positive()?,
        fanout: r.positive()?,
        rows: r.positive()?,
        calls: r.positive()?,
        input_bytes: r.positive()?,
        request_bytes: r.positive()?,
        output_bytes: r.positive()?,
        fuel: r.positive()?,
        work: r.positive()?,
        live_bytes: r.positive()?,
        original_events: r.positive()?,
    })
}

/// Strict, bounded V1 syntax decoder. The caller must still compile and
/// authorize the plan. Neither this function nor its types grant authority.
pub fn decode_rule_plan_v1(bytes: &[u8], bounds: RuleWireBoundsV1) -> Result<RulePlanV1> {
    read_plan(Reader::new(bytes, bounds)?)
}

/// Same syntax as `decode_rule_plan_v1`. Before each list or text allocation,
/// request its payload capacity in bytes, including the temporary stage ID.
/// A zero-byte request also polls for interruption between blocks of 64
/// list elements. Refusal stops decoding with Bounds. The caller holds all
/// charges until the result is dropped, and separately accounts for the root.
/// Does not measure allocator overhead or authorize the plan.
pub fn decode_rule_plan_with_admission_v1(
    bytes: &[u8],
    bounds: RuleWireBoundsV1,
    mut admit: impl FnMut(usize) -> bool,
) -> Result<RulePlanV1> {
    let mut reader = Reader::new(bytes, bounds)?;
    reader.admit = Some(&mut admit);
    read_plan(reader)
}

fn read_plan(mut r: Reader<'_>) -> Result<RulePlanV1> {
    r.array(4)?;
    if r.uint()? != 1 || r.id()? != "pre_fifo" {
        return Err(RuleWireErrorV1::Version);
    }
    let plan = RulePlanV1 {
        limits: limits(&mut r)?,
        groups: r.list(group)?,
    };
    if plan.groups.is_empty() {
        return Err(RuleWireErrorV1::Shape);
    }
    r.finish()?;
    Ok(plan)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleBatchInputV1 {
    pub group_id: String,
    pub node_id: String,
    pub first: u64,
    pub rows: Vec<Vec<u64>>,
}

/// Decode the exact action slot, with no event/state or authority inference.
pub fn decode_rule_batch_input_v1(
    bytes: &[u8],
    bounds: RuleWireBoundsV1,
) -> Result<RuleBatchInputV1> {
    let mut r = Reader::new(bytes, bounds)?;
    r.array(5)?;
    if r.uint()? != 1 {
        return Err(RuleWireErrorV1::Version);
    }
    let value = RuleBatchInputV1 {
        group_id: r.id()?,
        node_id: r.id()?,
        first: r.uint()?,
        rows: r.list(|r| r.list(Reader::uint))?,
    };
    let Some(first_row) = value.rows.first() else {
        return Err(RuleWireErrorV1::Shape);
    };
    if value.rows.iter().any(|row| row.len() != first_row.len()) {
        return Err(RuleWireErrorV1::Shape);
    }
    value
        .first
        .checked_add((value.rows.len() - 1) as u64)
        .ok_or(RuleWireErrorV1::Bounds)?;
    r.finish()?;
    Ok(value)
}

#[cfg(test)]
#[path = "rule_plan/rule_plan_tests.rs"]
mod tests;
