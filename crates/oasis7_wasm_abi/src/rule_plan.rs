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
mod tests {
    use super::*;

    const BOUNDS: RuleWireBoundsV1 = RuleWireBoundsV1 {
        max_bytes: 4096,
        max_items: 4096,
    };

    #[test]
    fn batch_fixed_vector_and_strict_bounds() {
        let bytes = [
            0x85, 1, 0x61, b'g', 0x61, b'n', 0, 0x82, 0x81, 23, 0x81, 0x18, 24,
        ];
        let input = decode_rule_batch_input_v1(&bytes, BOUNDS).unwrap();
        assert_eq!(input.rows, vec![vec![23], vec![24]]);
        assert_eq!(input.first, 0);
        assert_eq!(encode_rule_batch_input_v1(&input, BOUNDS).unwrap(), bytes);
        for end in 0..bytes.len() {
            assert!(decode_rule_batch_input_v1(&bytes[..end], BOUNDS).is_err());
        }
        assert_eq!(
            decode_rule_batch_input_v1(
                &bytes,
                RuleWireBoundsV1 {
                    max_bytes: 12,
                    ..BOUNDS
                }
            ),
            Err(RuleWireErrorV1::Bounds)
        );
        assert_eq!(
            decode_rule_batch_input_v1(
                &bytes,
                RuleWireBoundsV1 {
                    max_items: 2,
                    ..BOUNDS
                }
            ),
            Err(RuleWireErrorV1::Bounds)
        );
        let mut overlong = bytes.to_vec();
        overlong.splice(9..10, [0x18, 23]);
        assert_eq!(
            decode_rule_batch_input_v1(&overlong, BOUNDS),
            Err(RuleWireErrorV1::NonCanonical)
        );
        let mut negative = bytes;
        negative[9] = 0x20;
        assert!(decode_rule_batch_input_v1(&negative, BOUNDS).is_err());
        let mut trailing = bytes.to_vec();
        trailing.push(0);
        assert_eq!(
            decode_rule_batch_input_v1(&trailing, BOUNDS),
            Err(RuleWireErrorV1::Trailing)
        );
    }

    fn fixture_descriptor(id: &str) -> RuleDescriptorRefV1 {
        RuleDescriptorRefV1 {
            id: id.into(),
            version: "1".into(),
            hash: [0; 32],
        }
    }

    fn fixture_plan() -> RulePlanV1 {
        RulePlanV1 {
            limits: RulePlanLimitsV1 {
                groups: 1,
                nodes: 1,
                edges: 2,
                chain: 1,
                fanout: 1,
                rows: 1,
                calls: 1,
                input_bytes: 512,
                request_bytes: 512,
                output_bytes: 512,
                fuel: 1000,
                work: 1000,
                live_bytes: 1024,
                original_events: 1,
            },
            groups: vec![RuleGroupV1 {
                group_id: "g".into(),
                source: fixture_descriptor("s"),
                max_rows: 1,
                nodes: vec![RuleNodeV1 {
                    node_id: "n".into(),
                    system_id: "sys".into(),
                    instance_id: "i".into(),
                    module_id: "m".into(),
                    module_version: "1".into(),
                    module_manifest_hash: [1; 32],
                    wasm_hash: [2; 32],
                    interface_version: "wasm-1".into(),
                    metering_schedule_hash: [3; 32],
                    schema: fixture_descriptor("c"),
                    inputs: vec![RuleInputRefV1::Source(0)],
                    batch_limits: RuleBatchLimitsV1 {
                        rows: 1,
                        input_bytes: 512,
                        request_bytes: 512,
                        output_bytes: 512,
                        batches: 1,
                    },
                }],
                sinks: vec![RuleSinkV1 {
                    adapter: fixture_descriptor("a"),
                    inputs: vec![RuleInputRefV1::EarlierNode { node: 0, column: 0 }],
                }],
            }],
        }
    }

    #[test]
    fn plan_admission_stops_at_each_typed_request() {
        let plan = fixture_plan();
        let bytes = encode_rule_plan_v1(&plan, BOUNDS).unwrap();
        let mut requests = Vec::new();
        let actual = decode_rule_plan_with_admission_v1(&bytes, BOUNDS, |n| {
            requests.push(n);
            true
        })
        .unwrap();
        assert_eq!(actual, plan);
        assert_eq!(requests[0], "pre_fifo".len());
        assert_eq!(requests[1], size_of::<RuleGroupV1>());
        assert!(requests.contains(&size_of::<RuleNodeV1>()));
        assert!(requests.contains(&size_of::<RuleSinkV1>()));
        assert!(requests.contains(&size_of::<RuleInputRefV1>()));
        for stop in 1..=requests.len() {
            let mut seen = 0;
            let result = decode_rule_plan_with_admission_v1(&bytes, BOUNDS, |n| {
                assert_eq!(n, requests[seen]);
                seen += 1;
                seen < stop
            });
            assert_eq!(result, Err(RuleWireErrorV1::Bounds));
            assert_eq!(seen, stop);
        }
        for end in 0..=bytes.len() {
            let prefix = &bytes[..end];
            assert_eq!(
                decode_rule_plan_v1(prefix, BOUNDS),
                decode_rule_plan_with_admission_v1(prefix, BOUNDS, |_| true)
            );
        }
    }

    #[test]
    fn plan_admission_polls_inside_lists_without_owned_children() {
        let mut plan = fixture_plan();
        let bounds = RuleWireBoundsV1 {
            max_items: 4096,
            max_bytes: 16384,
        };
        for (count, polls) in [(64, 0), (65, 1), (129, 2)] {
            plan.groups[0].nodes[0].inputs = vec![RuleInputRefV1::Source(1); count];
            let wire = encode_rule_plan_v1(&plan, bounds).unwrap();
            let mut seen = 0;
            assert_eq!(
                decode_rule_plan_with_admission_v1(&wire, bounds, |bytes| {
                    seen += usize::from(bytes == 0);
                    true
                })
                .unwrap(),
                plan
            );
            assert_eq!(seen, polls);
            if polls != 0 {
                assert_eq!(
                    decode_rule_plan_with_admission_v1(&wire, bounds, |bytes| bytes != 0),
                    Err(RuleWireErrorV1::Bounds)
                );
            }
        }
    }

    #[test]
    fn plan_admission_checks_group_storage_before_invalid_elements() {
        let mut bytes = encode_rule_plan_v1(&fixture_plan(), BOUNDS).unwrap();
        let mut reader = Reader::new(&bytes, BOUNDS).unwrap();
        reader.array(4).unwrap();
        reader.uint().unwrap();
        reader.id().unwrap();
        limits(&mut reader).unwrap();
        let prefix = bytes.len() - reader.rest.len();
        bytes.truncate(prefix);
        bytes.extend([0x99, 0x03, 0xc0]);
        bytes.resize(bytes.len() + 960, 0);
        let bounds = RuleWireBoundsV1 {
            max_items: 1024,
            max_bytes: 4096,
        };
        assert_eq!(
            decode_rule_plan_v1(&bytes, bounds),
            Err(RuleWireErrorV1::Shape)
        );
        let mut requests = Vec::new();
        assert_eq!(
            decode_rule_plan_with_admission_v1(&bytes, bounds, |n| {
                requests.push(n);
                n <= 8
            }),
            Err(RuleWireErrorV1::Bounds)
        );
        assert_eq!(requests, [8, 960 * size_of::<RuleGroupV1>()]);
    }

    #[test]
    fn canonical_plan_comparison_requires_the_exact_body() {
        let plan = fixture_plan();
        let mut bytes = encode_rule_plan_v1(&plan, BOUNDS).unwrap();
        let exact = RuleWireBoundsV1 {
            max_bytes: bytes.len(),
            max_items: 62,
        };
        let matches = |body: &[u8]| rule_plan_encoding_matches_v1(&plan, body, exact);
        assert_eq!(matches(&bytes), Ok(true));
        for index in 0..bytes.len() {
            assert_eq!(matches(&bytes[..index]), Ok(false));
            bytes[index] ^= 1;
            assert_eq!(matches(&bytes), Ok(false));
            bytes[index] ^= 1;
        }
        bytes.push(0);
        assert_eq!(matches(&bytes), Ok(false));
    }

    #[test]
    fn canonical_plan_comparison_preserves_errors_after_mismatch() {
        let mut plan = fixture_plan();
        let body = encode_rule_plan_v1(&plan, BOUNDS).unwrap();
        for short in [
            RuleWireBoundsV1 {
                max_bytes: body.len() - 1,
                ..BOUNDS
            },
            RuleWireBoundsV1 {
                max_items: 61,
                ..BOUNDS
            },
        ] {
            for expected in [&body[..], &[]] {
                assert_eq!(
                    rule_plan_encoding_matches_v1(&plan, expected, short),
                    Err(RuleWireErrorV1::Bounds)
                );
            }
        }
        plan.groups[0].sinks[0].adapter.id.clear();
        assert_eq!(
            rule_plan_encoding_matches_v1(&plan, &[], BOUNDS),
            Err(RuleWireErrorV1::Shape)
        );
    }

    #[test]
    fn plan_roundtrip_and_hash_vectors() {
        let plan = fixture_plan();
        let bytes = encode_rule_plan_v1(&plan, BOUNDS).unwrap();
        assert_eq!(decode_rule_plan_v1(&bytes, BOUNDS).unwrap(), plan);
        assert_eq!(&bytes[..11], b"\x84\x01\x68pre_fifo");
        for end in 0..bytes.len() {
            assert!(decode_rule_plan_v1(&bytes[..end], BOUNDS).is_err());
        }
        let mut invalid = plan.clone();
        invalid.limits.groups = 0;
        assert_eq!(
            encode_rule_plan_v1(&invalid, BOUNDS),
            Err(RuleWireErrorV1::Shape)
        );
        let execution = rule_execution_hash_v1(
            &RuleExecutionBindingV1 {
                world_id: "w",
                branch_id: "b",
                authority_profile: "p",
                position: [1, 2],
                parent_root: [0; 32],
                ordered_input_hash: [1; 32],
            },
            BOUNDS,
        )
        .unwrap();
        assert_eq!(
            rule_hash_hex_v1(&execution),
            "4f55e1c5aef1520915e82f145c88787d1b3e8e3d758990ec843a7bbe3c4ce3ed"
        );
        let call = rule_call_hash_v1([0; 32], [1; 32], 3, 4, &[0x80], BOUNDS).unwrap();
        assert_eq!(
            rule_hash_hex_v1(&call),
            "917ccf5f0ebf5883966839be116cf18447a5650f6997dd09b3f7956c7c54cb21"
        );
        assert_eq!(bytes.len(), 306);
        let digest = rule_plan_hash_v1("v", [4; 32], [5; 32], &plan, BOUNDS).unwrap();
        assert_eq!(
            rule_hash_hex_v1(&digest),
            "130f1c0a67ee1d926d4baf2cf3db81104152fb4601ad6accc8744ac7e7ecb88c"
        );
        assert_ne!(
            digest,
            rule_plan_hash_v1("v", [4; 32], [6; 32], &plan, BOUNDS).unwrap()
        );
    }

    fn check_binding_hash(
        domain: &[u8],
        preimage: &[u8],
        items: usize,
        hash: impl Fn(RuleWireBoundsV1) -> Result<RuleHashV1>,
    ) {
        use sha2::{Digest, Sha256};
        let mut digest = Sha256::new();
        digest.update(domain);
        digest.update(preimage);
        let expected: RuleHashV1 = digest.finalize().into();
        let exact = RuleWireBoundsV1 {
            max_bytes: preimage.len(),
            max_items: items,
        };
        assert_eq!(hash(exact), Ok(expected));
        for short in [
            RuleWireBoundsV1 {
                max_bytes: exact.max_bytes - 1,
                ..exact
            },
            RuleWireBoundsV1 {
                max_items: items - 1,
                ..exact
            },
        ] {
            assert_eq!(hash(short), Err(RuleWireErrorV1::Bounds));
        }
    }

    #[test]
    fn execution_hash_preserves_position_and_bounded_identifiers() {
        let mut binding = RuleExecutionBindingV1 {
            world_id: "w",
            branch_id: "br",
            authority_profile: "profile",
            position: [23, 256],
            parent_root: [0x42; 32],
            ordered_input_hash: [0x24; 32],
        };
        let mut body = b"\x86\x61w\x62br\x67profile\x82\x17\x19\x01\x00".to_vec();
        body.extend_from_slice(&[0x58, 32]);
        body.extend_from_slice(&binding.parent_root);
        body.extend_from_slice(&[0x58, 32]);
        body.extend_from_slice(&binding.ordered_input_hash);
        // Six fields including a two-element position, plus the outer array.
        check_binding_hash(b"oasis7/rule-execution/v1\0", &body, 9, |bounds| {
            rule_execution_hash_v1(&binding, bounds)
        });
        for invalid in ["", &"p".repeat(257)] {
            binding.authority_profile = invalid;
            assert_eq!(
                rule_execution_hash_v1(&binding, BOUNDS),
                Err(RuleWireErrorV1::Shape)
            );
        }
    }

    #[test]
    fn call_hash_preserves_action_byte_string_boundaries() {
        for (len, header) in [
            (0, &[0x40][..]),
            (23, &[0x57]),
            (24, &[0x58, 24]),
            (255, &[0x58, 255]),
            (256, &[0x59, 1, 0]),
            (65536, &[0x5a, 0, 1, 0, 0]),
        ] {
            let action = vec![0xa5; len];
            let mut body = vec![0x85, 0x58, 32];
            body.extend_from_slice(&[1; 32]);
            body.extend_from_slice(&[0x58, 32]);
            body.extend_from_slice(&[2; 32]);
            body.extend_from_slice(&[0x18, 24, 0x1b]);
            body.extend_from_slice(&u64::MAX.to_be_bytes());
            body.extend_from_slice(header);
            body.extend_from_slice(&action);
            check_binding_hash(b"oasis7/rule-call/v1\0", &body, 6, |bounds| {
                rule_call_hash_v1([1; 32], [2; 32], 24, u64::MAX, &action, bounds)
            });
        }
    }

    #[test]
    fn plan_hash_covers_the_complete_bounded_preimage() {
        use sha2::{Digest, Sha256};
        let plan = fixture_plan();
        let body = encode_rule_plan_v1(&plan, BOUNDS).unwrap();
        // The fixture consumes 62 items. The outer array, version and two
        // digests add four more, independent of the version's CBOR width.
        for (len, header) in [
            (1, &[0x61][..]),
            (23, &[0x77]),
            (24, &[0x78, 24]),
            (255, &[0x78, 255]),
            (256, &[0x79, 1, 0]),
        ] {
            let version = "v".repeat(len);
            let mut preimage = vec![0x84];
            preimage.extend_from_slice(header);
            preimage.extend_from_slice(version.as_bytes());
            for digest in [[4; 32], [5; 32]] {
                preimage.extend_from_slice(&[0x58, 32]);
                preimage.extend_from_slice(&digest);
            }
            preimage.extend_from_slice(&body);
            let mut reference = Sha256::new();
            reference.update(b"oasis7/rule-plan/v1\0");
            reference.update(&preimage);
            let expected: RuleHashV1 = reference.finalize().into();
            let exact = RuleWireBoundsV1 {
                max_bytes: preimage.len(),
                max_items: 66,
            };
            let hash = |bounds| rule_plan_hash_v1(&version, [4; 32], [5; 32], &plan, bounds);
            assert_eq!(hash(exact), Ok(expected));
            assert_eq!(
                hash(RuleWireBoundsV1 {
                    max_bytes: exact.max_bytes - 1,
                    ..exact
                }),
                Err(RuleWireErrorV1::Bounds)
            );
            assert_eq!(
                hash(RuleWireBoundsV1 {
                    max_items: exact.max_items - 1,
                    ..exact
                }),
                Err(RuleWireErrorV1::Bounds)
            );
        }
    }

    #[test]
    fn plan_hash_rejects_invalid_version_and_late_encoding_errors() {
        let mut plan = fixture_plan();
        for version in ["", &"v".repeat(257)] {
            assert_eq!(
                rule_plan_hash_v1(version, [4; 32], [5; 32], &plan, BOUNDS),
                Err(RuleWireErrorV1::Shape)
            );
        }
        plan.groups[0].sinks[0].adapter.id.clear();
        assert_eq!(
            rule_plan_hash_v1("v", [4; 32], [5; 32], &plan, BOUNDS),
            Err(RuleWireErrorV1::Shape)
        );
    }

    #[test]
    fn raw_result_checks_trace_row_types_and_actual_bytes() {
        use crate::{ModuleCallRequest, ModuleEmit, ModuleLimits, ModuleOutput};
        let request = ModuleCallRequest {
            module_id: "m".into(),
            wasm_hash: "hash".into(),
            trace_id: "a".repeat(64),
            entrypoint: "call".into(),
            input: Vec::new(),
            wasm_bytes: Default::default(),
            limits: ModuleLimits {
                max_output_bytes: 4096,
                max_emits: 1,
                ..Default::default()
            },
        };
        let expected = RuleResultExpectationV1 {
            first: 7,
            rows: 2,
            columns: &[(0, 100)],
        };
        let encode = |payload| {
            crate::encode_canonical_cbor(&ModuleOutput {
                new_state: None,
                effects: vec![],
                emits: vec![ModuleEmit {
                    kind: "runtime.rule_result.v1".into(),
                    payload,
                }],
                tick_lifecycle: None,
                output_bytes: 0,
            })
            .unwrap()
        };
        let good = encode(serde_json::json!([
            1,
            request.trace_id,
            [[7, [23]], [8, [24]]]
        ]));
        let result = decode_rule_result_v1(&good, &request, expected, BOUNDS).unwrap();
        assert_eq!(result.rows, vec![vec![23], vec![24]]);
        assert_eq!(result.actual_output_bytes, good.len() as u64);
        for bad in [
            serde_json::json!([1, "b".repeat(64), [[7, [23]], [8, [24]]]]),
            serde_json::json!([1, request.trace_id, [[7, [23]], [7, [24]]]]),
            serde_json::json!([1, request.trace_id, [[7, [23]]]]),
            serde_json::json!([1, request.trace_id, [[7, [-1]], [8, [24]]]]),
            serde_json::json!([1, request.trace_id, [[7, [23.5]], [8, [24]]]]),
            serde_json::json!([1, request.trace_id, [[7, [101]], [8, [24]]]]),
        ] {
            assert!(decode_rule_result_v1(&encode(bad), &request, expected, BOUNDS).is_err());
        }
        let mut short = request.clone();
        short.limits.max_output_bytes = good.len() as u64 - 1;
        assert_eq!(
            decode_rule_result_v1(&good, &short, expected, BOUNDS),
            Err(RuleWireErrorV1::Bounds)
        );
    }
}
