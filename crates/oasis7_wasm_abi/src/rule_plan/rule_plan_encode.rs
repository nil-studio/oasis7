//! Canonical V1 writer; the same bounded syntax is used for digest preimages.
use super::*;
use sha2::{Digest, Sha256};

// All destinations use the same syntax and bounds. Only callers that
// return encoded bytes need to retain the complete CBOR value.
trait Output {
    fn write_chunk(&mut self, bytes: &[u8]) -> Result<()>;
}

impl Output for Vec<u8> {
    fn write_chunk(&mut self, bytes: &[u8]) -> Result<()> {
        self.try_reserve(bytes.len())
            .map_err(|_| RuleWireErrorV1::Bounds)?;
        self.extend_from_slice(bytes);
        Ok(())
    }
}

impl Output for Sha256 {
    fn write_chunk(&mut self, bytes: &[u8]) -> Result<()> {
        self.update(bytes);
        Ok(())
    }
}

struct Writer<T> {
    output: T,
    remaining: RuleWireBoundsV1,
}

impl<O: Output> Writer<O> {
    fn new(output: O, bounds: RuleWireBoundsV1) -> Self {
        Self {
            output,
            remaining: bounds,
        }
    }

    fn append(&mut self, bytes: &[u8]) -> Result<()> {
        self.remaining.max_bytes = self
            .remaining
            .max_bytes
            .checked_sub(bytes.len())
            .ok_or(RuleWireErrorV1::Bounds)?;
        self.output.write_chunk(bytes)
    }

    fn head(&mut self, major: u8, value: u64) -> Result<()> {
        self.remaining.max_items = self
            .remaining
            .max_items
            .checked_sub(1)
            .ok_or(RuleWireErrorV1::Bounds)?;
        let tag = major << 5;
        let bytes = value.to_be_bytes();
        match value {
            0..=23 => self.append(&[tag | value as u8]),
            24..=255 => {
                self.append(&[tag | 24])?;
                self.append(&bytes[7..])
            }
            256..=65_535 => {
                self.append(&[tag | 25])?;
                self.append(&bytes[6..])
            }
            65_536..=4_294_967_295 => {
                self.append(&[tag | 26])?;
                self.append(&bytes[4..])
            }
            _ => {
                self.append(&[tag | 27])?;
                self.append(&bytes)
            }
        }
    }

    fn uint(&mut self, value: u64) -> Result<()> {
        self.head(0, value)
    }

    fn positive(&mut self, value: u64) -> Result<()> {
        if value == 0 {
            return Err(RuleWireErrorV1::Shape);
        }
        self.uint(value)
    }

    fn array(&mut self, count: usize) -> Result<()> {
        self.head(
            4,
            u64::try_from(count).map_err(|_| RuleWireErrorV1::Bounds)?,
        )
    }

    fn id(&mut self, value: &str) -> Result<()> {
        if !(1..=256).contains(&value.len()) {
            return Err(RuleWireErrorV1::Shape);
        }
        self.head(3, value.len() as u64)?;
        self.append(value.as_bytes())
    }

    fn bytes(&mut self, value: &[u8]) -> Result<()> {
        self.head(
            2,
            u64::try_from(value.len()).map_err(|_| RuleWireErrorV1::Bounds)?,
        )?;
        self.append(value)
    }

    fn list<T>(
        &mut self,
        values: &[T],
        encode: impl Fn(&mut Self, &T) -> Result<()>,
    ) -> Result<()> {
        self.array(values.len())?;
        for value in values {
            encode(self, value)?;
        }
        Ok(())
    }
}

fn descriptor(w: &mut Writer<impl Output>, value: &RuleDescriptorRefV1) -> Result<()> {
    w.array(3)?;
    w.id(&value.id)?;
    w.id(&value.version)?;
    w.bytes(&value.hash)
}

fn input_ref(w: &mut Writer<impl Output>, value: &RuleInputRefV1) -> Result<()> {
    match *value {
        RuleInputRefV1::Source(column) => {
            w.array(2)?;
            w.uint(0)?;
            w.uint(column)
        }
        RuleInputRefV1::EarlierNode { node, column } => {
            w.array(3)?;
            w.uint(1)?;
            w.uint(node)?;
            w.uint(column)
        }
    }
}

fn node(w: &mut Writer<impl Output>, value: &RuleNodeV1) -> Result<()> {
    w.array(12)?;
    for id in [
        &value.node_id,
        &value.system_id,
        &value.instance_id,
        &value.module_id,
        &value.module_version,
    ] {
        w.id(id)?;
    }
    w.bytes(&value.module_manifest_hash)?;
    w.bytes(&value.wasm_hash)?;
    w.id(&value.interface_version)?;
    w.bytes(&value.metering_schedule_hash)?;
    descriptor(w, &value.schema)?;
    w.list(&value.inputs, input_ref)?;
    let b = &value.batch_limits;
    w.array(5)?;
    for n in [
        b.rows,
        b.input_bytes,
        b.request_bytes,
        b.output_bytes,
        b.batches,
    ] {
        w.positive(n)?;
    }
    Ok(())
}

fn sink(w: &mut Writer<impl Output>, value: &RuleSinkV1) -> Result<()> {
    w.array(2)?;
    descriptor(w, &value.adapter)?;
    w.list(&value.inputs, input_ref)
}

fn group(w: &mut Writer<impl Output>, value: &RuleGroupV1) -> Result<()> {
    if value.nodes.is_empty() || value.sinks.is_empty() {
        return Err(RuleWireErrorV1::Shape);
    }
    w.array(5)?;
    w.id(&value.group_id)?;
    descriptor(w, &value.source)?;
    w.positive(value.max_rows)?;
    w.list(&value.nodes, node)?;
    w.list(&value.sinks, sink)
}

fn plan(w: &mut Writer<impl Output>, value: &RulePlanV1) -> Result<()> {
    if value.groups.is_empty() {
        return Err(RuleWireErrorV1::Shape);
    }
    w.array(4)?;
    w.uint(1)?;
    w.id("pre_fifo")?;
    let l = &value.limits;
    w.array(14)?;
    for n in [
        l.groups,
        l.nodes,
        l.edges,
        l.chain,
        l.fanout,
        l.rows,
        l.calls,
        l.input_bytes,
        l.request_bytes,
        l.output_bytes,
        l.fuel,
        l.work,
        l.live_bytes,
        l.original_events,
    ] {
        w.positive(n)?;
    }
    w.list(&value.groups, group)
}

pub fn encode_rule_plan_v1(value: &RulePlanV1, bounds: RuleWireBoundsV1) -> Result<Vec<u8>> {
    let mut w = Writer::new(Vec::new(), bounds);
    plan(&mut w, value)?;
    Ok(w.output)
}

/// Compare the entire canonical encoding with a borrowed body. A mismatch
/// does not hide a subsequent encoding error or relax either writer bound.
pub fn rule_plan_encoding_matches_v1(
    value: &RulePlanV1,
    body: &[u8],
    bounds: RuleWireBoundsV1,
) -> Result<bool> {
    struct Comparison<'a>(Option<&'a [u8]>);

    impl Output for Comparison<'_> {
        fn write_chunk(&mut self, bytes: &[u8]) -> Result<()> {
            self.0 = self.0.and_then(|rest| rest.strip_prefix(bytes));
            Ok(())
        }
    }

    let mut w = Writer::new(Comparison(Some(body)), bounds);
    plan(&mut w, value)?;
    Ok(matches!(w.output.0, Some([])))
}

pub fn encode_rule_batch_input_v1(
    value: &RuleBatchInputV1,
    bounds: RuleWireBoundsV1,
) -> Result<Vec<u8>> {
    let Some(row) = value.rows.first() else {
        return Err(RuleWireErrorV1::Shape);
    };
    if value.rows.iter().any(|other| other.len() != row.len()) {
        return Err(RuleWireErrorV1::Shape);
    }
    value
        .first
        .checked_add((value.rows.len() - 1) as u64)
        .ok_or(RuleWireErrorV1::Bounds)?;
    let mut w = Writer::new(Vec::new(), bounds);
    w.array(5)?;
    w.uint(1)?;
    w.id(&value.group_id)?;
    w.id(&value.node_id)?;
    w.uint(value.first)?;
    w.list(&value.rows, |w, row| w.list(row, |w, n| w.uint(*n)))?;
    Ok(w.output)
}

fn start_hash(domain: &str) -> Sha256 {
    let mut digest = Sha256::new();
    digest.update(domain.as_bytes());
    digest.update([0]);
    digest
}

/// The position is the original batch and ordinary-Tick ordinal, not wall clock.
pub struct RuleExecutionBindingV1<'a> {
    pub world_id: &'a str,
    pub branch_id: &'a str,
    pub authority_profile: &'a str,
    pub position: [u64; 2],
    pub parent_root: RuleHashV1,
    pub ordered_input_hash: RuleHashV1,
}

pub fn rule_execution_hash_v1(
    value: &RuleExecutionBindingV1<'_>,
    bounds: RuleWireBoundsV1,
) -> Result<RuleHashV1> {
    let mut w = Writer::new(start_hash("oasis7/rule-execution/v1"), bounds);
    w.array(6)?;
    w.id(value.world_id)?;
    w.id(value.branch_id)?;
    w.id(value.authority_profile)?;
    w.array(2)?;
    w.uint(value.position[0])?;
    w.uint(value.position[1])?;
    w.bytes(&value.parent_root)?;
    w.bytes(&value.ordered_input_hash)?;
    Ok(w.output.finalize().into())
}

pub fn rule_plan_hash_v1(
    execution_version: &str,
    governing_manifest_hash: RuleHashV1,
    activation_id: RuleHashV1,
    value: &RulePlanV1,
    bounds: RuleWireBoundsV1,
) -> Result<RuleHashV1> {
    // The domain separator stays outside the bounded CBOR preimage.
    let mut w = Writer::new(start_hash("oasis7/rule-plan/v1"), bounds);
    w.array(4)?;
    w.id(execution_version)?;
    w.bytes(&governing_manifest_hash)?;
    w.bytes(&activation_id)?;
    plan(&mut w, value)?;
    Ok(w.output.finalize().into())
}

pub fn rule_call_hash_v1(
    execution: RuleHashV1,
    plan_hash: RuleHashV1,
    time: u64,
    journal_height: u64,
    action_bytes: &[u8],
    bounds: RuleWireBoundsV1,
) -> Result<RuleHashV1> {
    let mut w = Writer::new(start_hash("oasis7/rule-call/v1"), bounds);
    w.array(5)?;
    w.bytes(&execution)?;
    w.bytes(&plan_hash)?;
    w.uint(time)?;
    w.uint(journal_height)?;
    w.bytes(action_bytes)?;
    Ok(w.output.finalize().into())
}

pub fn rule_hash_hex_v1(value: &RuleHashV1) -> String {
    use std::fmt::Write;
    let mut hex = String::with_capacity(64);
    for byte in value {
        write!(&mut hex, "{byte:02x}").expect("writing to String cannot fail");
    }
    hex
}
