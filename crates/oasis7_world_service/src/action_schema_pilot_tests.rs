//! P0-A design experiment only: real Action types and existing resource/CBOR APIs.
//! Strict sample path; no production entrypoint or independent allocator qualification.
//! The separate inventory experiment is deliberately NOT a bounded decoder.
use oasis7_agent_api::world_action::{
    Action, GeoPos, MaterialLedgerId, MaterialTransitPriority, WorldRuleCommandV1,
};
use oasis7_proto::{
    cbor_decode_preflight::{
        CborPreflightErrorV1, CborPreflightWorkV1, preflight_definite_cbor_v1,
    },
    memory_budget::{MemoryBudget, MemoryClass, MemoryReservation, ReservedValue},
};
use oasis7_wasm_abi::{
    CanonicalCborAllocator, CanonicalCborStreamContextV1, CanonicalCborStreamError,
    CanonicalCborWorkV1, compare_canonical_cbor_v1, encode_canonical_cbor,
};
use std::cell::Cell;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Error {
    Invalid,
    Limit,
    Cancelled,
    Unsupported,
    Capacity,
}

type Result<T> = std::result::Result<T, Error>;

struct Meter<'a> {
    memory: &'a MemoryBudget,
    peak: Cell<usize>,
    steps: Cell<u64>,
    bytes: Cell<u64>,
    polls: Cell<usize>,
    cancel_at: usize,
}

impl<'a> Meter<'a> {
    fn new(memory: &'a MemoryBudget, cancel_at: usize) -> Self {
        Self {
            memory,
            peak: Cell::new(memory.used()),
            steps: Cell::new(1_000_000),
            bytes: Cell::new(16_000_000),
            polls: Cell::new(0),
            cancel_at,
        }
    }

    fn cancelled(&self) -> bool {
        let count = self.polls.get() + 1;
        self.polls.set(count);
        count >= self.cancel_at
    }

    fn debit(&self, steps: u64, bytes: u64) -> Result<()> {
        if self.cancelled() {
            return Err(Error::Cancelled);
        }
        self.steps
            .set(self.steps.get().checked_sub(steps).ok_or(Error::Limit)?);
        self.bytes
            .set(self.bytes.get().checked_sub(bytes).ok_or(Error::Limit)?);
        Ok(())
    }

    fn charge(&self, bytes: usize) -> Result<MemoryReservation> {
        self.debit(1, 0)?;
        let reservation = self
            .memory
            .reserve(bytes, MemoryClass::Ordinary)
            .map_err(|_| Error::Limit)?;
        self.peak.set(self.peak.get().max(self.memory.used()));
        Ok(reservation)
    }
}

impl CanonicalCborAllocator for Meter<'_> {
    type Charge = MemoryReservation;

    fn reserve(&self, bytes: usize) -> std::result::Result<Self::Charge, CanonicalCborStreamError> {
        self.charge(bytes).map_err(stream_error)
    }

    fn charge_work(
        &self,
        steps: u64,
        bytes: u64,
    ) -> std::result::Result<(), CanonicalCborStreamError> {
        self.debit(steps, bytes).map_err(stream_error)
    }
}

fn stream_error(error: Error) -> CanonicalCborStreamError {
    match error {
        Error::Cancelled => CanonicalCborStreamError::Cancelled,
        _ => CanonicalCborStreamError::ResourceLimited("pilot"),
    }
}

struct Frame<'a, 'b> {
    meter: &'a Meter<'b>,
    retained: MemoryReservation,
}

impl Frame<'_, '_> {
    fn reserve(&mut self, bytes: usize) -> Result<()> {
        self.retained
            .merge(&mut self.meter.charge(bytes)?)
            .map_err(|_| Error::Limit)
    }
}

// Test-only cursor over a definite, preflighted CBOR input. No Value tree.
// Every repeated scan is debited; recursion is capped independently.
struct Cursor<'a, 'b, 'c> {
    input: &'a [u8],
    at: usize,
    meter: &'b Meter<'c>,
}

impl<'a, 'b, 'c> Cursor<'a, 'b, 'c> {
    fn new(input: &'a [u8], meter: &'b Meter<'c>) -> Self {
        Self {
            input,
            at: 0,
            meter,
        }
    }

    fn take(&mut self, len: usize) -> Result<&'a [u8]> {
        self.meter.debit(1, len as u64)?;
        let end = self.at.checked_add(len).ok_or(Error::Invalid)?;
        let out = self.input.get(self.at..end).ok_or(Error::Invalid)?;
        self.at = end;
        Ok(out)
    }

    fn head(&mut self) -> Result<(u8, u64)> {
        let first = self.take(1)?[0];
        let number = match first & 31 {
            n @ 0..=23 => u64::from(n),
            24 => u64::from(self.take(1)?[0]),
            25 => u64::from(u16::from_be_bytes(
                self.take(2)?.try_into().map_err(|_| Error::Invalid)?,
            )),
            26 => u64::from(u32::from_be_bytes(
                self.take(4)?.try_into().map_err(|_| Error::Invalid)?,
            )),
            27 => u64::from_be_bytes(self.take(8)?.try_into().map_err(|_| Error::Invalid)?),
            _ => return Err(Error::Invalid),
        };
        Ok((first >> 5, number))
    }

    fn item(&mut self, depth: usize) -> Result<&'a [u8]> {
        if depth > 64 {
            return Err(Error::Limit);
        }
        let start = self.at;
        let (major, n) = self.head()?;
        match major {
            0 | 1 | 7 => {}
            2 | 3 => {
                self.take(usize::try_from(n).map_err(|_| Error::Limit)?)?;
            }
            4 | 5 => {
                let count = n
                    .checked_mul(if major == 5 { 2 } else { 1 })
                    .ok_or(Error::Limit)?;
                if count > (self.input.len() - self.at) as u64 {
                    return Err(Error::Invalid);
                }
                for _ in 0..count {
                    self.item(depth + 1)?;
                }
            }
            _ => return Err(Error::Invalid),
        }
        Ok(&self.input[start..self.at])
    }

    fn finish(&self) -> Result<()> {
        if self.at == self.input.len() {
            Ok(())
        } else {
            Err(Error::Invalid)
        }
    }
}

fn text<'a>(input: &'a [u8], meter: &Meter<'_>) -> Result<&'a str> {
    let mut c = Cursor::new(input, meter);
    let (kind, n) = c.head()?;
    if kind != 3 {
        return Err(Error::Invalid);
    }
    let value = std::str::from_utf8(c.take(usize::try_from(n).map_err(|_| Error::Limit)?)?)
        .map_err(|_| Error::Invalid)?;
    c.finish()?;
    Ok(value)
}

// One bounded record scanner. Field descriptors and construction below are
// deliberately small; a real generator must prove ownership/Serde identity.
struct Record<'a, const N: usize> {
    fields: [Option<&'a [u8]>; N],
    names: [&'static str; N],
}

impl<'a, const N: usize> Record<'a, N> {
    fn scan(input: &'a [u8], names: [&'static str; N], meter: &Meter<'_>) -> Result<Self> {
        let mut c = Cursor::new(input, meter);
        let (kind, count) = c.head()?;
        if kind != 5 || count > N as u64 {
            return Err(Error::Invalid);
        }
        let mut fields = [None; N];
        for _ in 0..count {
            let name = text(c.item(0)?, meter)?;
            let mut index = None;
            for (i, candidate) in names.iter().enumerate() {
                meter.debit(1, name.len().max(candidate.len()) as u64)?;
                if name == *candidate {
                    index = Some(i);
                    break;
                }
            }
            let index = index.ok_or(Error::Invalid)?;
            if fields[index].is_some() {
                return Err(Error::Invalid);
            }
            fields[index] = Some(c.item(0)?);
        }
        c.finish()?;
        Ok(Self { fields, names })
    }

    fn get(&self, name: &str, meter: &Meter<'_>) -> Result<Option<&'a [u8]>> {
        for (index, candidate) in self.names.iter().enumerate() {
            meter.debit(1, name.len().max(candidate.len()) as u64)?;
            if *candidate == name {
                return Ok(self.fields[index]);
            }
        }
        Err(Error::Invalid)
    }

    fn required(&self, name: &str, meter: &Meter<'_>) -> Result<&'a [u8]> {
        self.get(name, meter)?.ok_or(Error::Invalid)
    }
}

trait Seed: Sized {
    fn read(input: &[u8], frame: &mut Frame<'_, '_>) -> Result<Self>;
}

fn owned_text(value: &str, frame: &mut Frame<'_, '_>) -> Result<String> {
    frame.reserve(value.len())?;
    let mut out = String::new();
    out.try_reserve_exact(value.len())
        .map_err(|_| Error::Capacity)?;
    // Experiment checks the actual supported allocator capacity; this is not
    // a general pre-allocation proof for arbitrary allocators/toolchains.
    if out.capacity() != value.len() {
        return Err(Error::Capacity);
    }
    frame.meter.debit(1, value.len() as u64)?;
    out.push_str(value);
    Ok(out)
}

impl Seed for String {
    fn read(input: &[u8], frame: &mut Frame<'_, '_>) -> Result<Self> {
        owned_text(text(input, frame.meter)?, frame)
    }
}

impl Seed for u8 {
    fn read(input: &[u8], frame: &mut Frame<'_, '_>) -> Result<Self> {
        u8::try_from(i64::read(input, frame)?).map_err(|_| Error::Invalid)
    }
}

impl Seed for i64 {
    fn read(input: &[u8], frame: &mut Frame<'_, '_>) -> Result<Self> {
        let mut c = Cursor::new(input, frame.meter);
        let (kind, n) = c.head()?;
        let n = i64::try_from(n).map_err(|_| Error::Invalid)?;
        c.finish()?;
        match kind {
            0 => Ok(n),
            1 => Ok(-1 - n),
            _ => Err(Error::Invalid),
        }
    }
}

impl Seed for bool {
    fn read(input: &[u8], frame: &mut Frame<'_, '_>) -> Result<Self> {
        frame.meter.debit(1, input.len() as u64)?;
        match input {
            [0xf4] => Ok(false),
            [0xf5] => Ok(true),
            _ => Err(Error::Invalid),
        }
    }
}

impl<T: Seed> Seed for Option<T> {
    fn read(input: &[u8], frame: &mut Frame<'_, '_>) -> Result<Self> {
        frame.meter.debit(1, 1)?;
        if input == [0xf6] {
            Ok(None)
        } else {
            T::read(input, frame).map(Some)
        }
    }
}

impl<T: Seed> Seed for Vec<T> {
    fn read(input: &[u8], frame: &mut Frame<'_, '_>) -> Result<Self> {
        let meter = frame.meter;
        let mut c = Cursor::new(input, meter);
        let (kind, count) = c.head()?;
        if kind != 4 || count > input.len() as u64 {
            return Err(Error::Invalid);
        }
        let n = usize::try_from(count).map_err(|_| Error::Limit)?;
        frame.reserve(
            n.checked_mul(std::mem::size_of::<T>())
                .ok_or(Error::Limit)?,
        )?;
        let mut out = Vec::new();
        out.try_reserve_exact(n).map_err(|_| Error::Capacity)?;
        if out.capacity() != n {
            return Err(Error::Capacity);
        }
        for _ in 0..n {
            out.push(T::read(c.item(0)?, frame)?);
        }
        c.finish()?;
        Ok(out)
    }
}

impl Seed for MaterialTransitPriority {
    fn read(input: &[u8], frame: &mut Frame<'_, '_>) -> Result<Self> {
        match text(input, frame.meter)? {
            "urgent" => Ok(Self::Urgent),
            "standard" => Ok(Self::Standard),
            _ => Err(Error::Invalid),
        }
    }
}

// Only a pilot of the proposed owner hook: production must unify the prefix
// rules with domain_types rather than keeping this parallel implementation.
impl Seed for MaterialLedgerId {
    fn read(input: &[u8], frame: &mut Frame<'_, '_>) -> Result<Self> {
        let value = text(input, frame.meter)?;
        if value == "world" {
            return Ok(Self::World);
        }
        let (prefix, rest) = value.split_once(':').ok_or(Error::Invalid)?;
        frame.meter.debit(1, value.len() as u64)?;
        if rest.trim().is_empty() {
            return Err(Error::Invalid);
        }
        match prefix {
            "agent" => Ok(Self::Agent(owned_text(rest, frame)?)),
            "site" => Ok(Self::Site(owned_text(rest, frame)?)),
            "factory" => Ok(Self::Factory(owned_text(rest, frame)?)),
            _ => Err(Error::Invalid),
        }
    }
}

macro_rules! field {
    ($record:ident, $frame:ident, $name:ident, required) => {
        Seed::read($record.required(stringify!($name), $frame.meter)?, $frame)?
    };
    ($record:ident, $frame:ident, $name:ident, default) => {
        match $record.get(stringify!($name), $frame.meter)? {
            Some(value) => Seed::read(value, $frame)?,
            None => Default::default(),
        }
    };
}

macro_rules! record {
    ($input:expr, $frame:ident, $($constructor:ident)::+, {$($name:ident : $mode:ident),+ $(,)?}) => {{
        let data = Record::scan($input, [$(stringify!($name)),+], $frame.meter)?;
        Ok($($constructor)::+ { $($name: field!(data, $frame, $name, $mode)),+ })
    }};
}

// This pilot accepts only canonical integer GeoPos; the legacy float
// compatibility is deliberately not claimed.
impl Seed for GeoPos {
    fn read(input: &[u8], frame: &mut Frame<'_, '_>) -> Result<Self> {
        record!(input, frame, Self, {x_cm: required, y_cm: required, z_cm: required})
    }
}

impl Seed for WorldRuleCommandV1 {
    fn read(input: &[u8], frame: &mut Frame<'_, '_>) -> Result<Self> {
        let record = Record::scan(input, ["kind", "data"], frame.meter)?;
        let tag = text(record.required("kind", frame.meter)?, frame.meter)?;
        let data = record.required("data", frame.meter)?;
        match tag {
            "OpenOrganizationProtection" => {
                record!(data, frame, Self::OpenOrganizationProtection, {
                    organization_id: required
                })
            }
            "DepositOrganizationEstate" => record!(data, frame, Self::DepositOrganizationEstate, {
                organization_id: required, material: required, amount: required, held_in_trust: required
            }),
            _ => Err(Error::Unsupported),
        }
    }
}

fn decode_fields(input: &[u8], frame: &mut Frame<'_, '_>) -> Result<Action> {
    let envelope = Record::scan(input, ["type", "data"], frame.meter)?;
    let tag = text(envelope.required("type", frame.meter)?, frame.meter)?;
    let data = envelope.required("data", frame.meter)?;
    match tag {
        "MoveAgent" => record!(data, frame, Action::MoveAgent, {
            agent_id: required, to: required
        }),
        "QueryObservation" => record!(data, frame, Action::QueryObservation, {
            agent_id: required
        }),
        "DeployModuleArtifact" => record!(data, frame, Action::DeployModuleArtifact, {
            publisher_agent_id: required, wasm_hash: required, wasm_bytes: required
        }),
        "WorldRule" => record!(data, frame, Action::WorldRule, {
            actor_id: required, request_id: required, command: required
        }),
        "TransferMaterial" => record!(data, frame, Action::TransferMaterial, {
            requester_agent_id: required, from_ledger: required, to_ledger: required,
            kind: required, amount: required, distance_km: required, priority: default,
            route_id: default, route_ids: default, auto_reroute: default
        }),
        _ => Err(Error::Unsupported),
    }
}

fn decode(input: &[u8], meter: &Meter<'_>) -> Result<ReservedValue<Action>> {
    let mut preflight = CborPreflightWorkV1 {
        bytes_remaining: meter.bytes.get(),
        values_remaining: meter.steps.get(),
        max_depth: 64,
    };
    let shape = preflight_definite_cbor_v1(input, &mut preflight, || meter.cancelled());
    meter.bytes.set(preflight.bytes_remaining);
    meter.steps.set(preflight.values_remaining);
    shape.map_err(|e| match e {
        CborPreflightErrorV1::Invalid => Error::Invalid,
        CborPreflightErrorV1::ResourceLimited => Error::Limit,
        CborPreflightErrorV1::Cancelled => Error::Cancelled,
    })?;

    let mut frame = Frame {
        meter,
        retained: meter.charge(0)?,
    };
    let action = decode_fields(input, &mut frame)?;
    let mut compare = CanonicalCborStreamContextV1::new(
        meter,
        CanonicalCborWorkV1 {
            visits_remaining: meter.steps.get(),
            bytes_remaining: meter.bytes.get(),
            max_depth: 64,
            max_map_keys: 64,
            max_key_bytes: 1024,
        },
        || meter.cancelled(),
    );
    let equal = compare_canonical_cbor_v1(&action, input, &mut compare).map_err(|e| match e {
        CanonicalCborStreamError::Cancelled => Error::Cancelled,
        CanonicalCborStreamError::ResourceLimited(_) => Error::Limit,
        _ => Error::Invalid,
    })?;
    if !equal {
        return Err(Error::Invalid);
    }
    Ok(frame.retained.retain(action))
}

fn sample_actions() -> [Action; 6] {
    [
        Action::MoveAgent {
            agent_id: "pilot-agent".into(),
            to: GeoPos::new(17, -9, 3),
        },
        Action::QueryObservation {
            agent_id: "pilot-query".into(),
        },
        Action::TransferMaterial {
            requester_agent_id: "pilot-agent".into(),
            from_ledger: MaterialLedgerId::agent("source"),
            to_ledger: MaterialLedgerId::factory("sink"),
            kind: "copper".into(),
            amount: 51,
            distance_km: 8,
            priority: Some(MaterialTransitPriority::Urgent),
            route_id: Some("direct".into()),
            route_ids: vec!["first".into(), "second".into()],
            auto_reroute: true,
        },
        Action::TransferMaterial {
            requester_agent_id: "pilot-default".into(),
            from_ledger: MaterialLedgerId::world(),
            to_ledger: MaterialLedgerId::site("site"),
            kind: "ore".into(),
            amount: 1,
            distance_km: 0,
            priority: None,
            route_id: None,
            route_ids: Vec::new(),
            auto_reroute: false,
        },
        Action::DeployModuleArtifact {
            publisher_agent_id: "pilot-publisher".into(),
            wasm_hash: "pilot-hash".into(),
            wasm_bytes: (0..=255).cycle().take(4096).collect(),
        },
        Action::WorldRule {
            actor_id: "pilot-owner".into(),
            request_id: "pilot-rule".into(),
            command: WorldRuleCommandV1::DepositOrganizationEstate {
                organization_id: "pilot-org".into(),
                material: "ore".into(),
                amount: 37,
                held_in_trust: true,
            },
        },
    ]
}

#[test]
fn real_action_canonical_differential_and_exact_admission_peak() {
    for expected in sample_actions() {
        // Independent existing production encoder and ordinary legacy decoder.
        let bytes = encode_canonical_cbor(&expected).unwrap();
        assert_eq!(serde_cbor::from_slice::<Action>(&bytes).unwrap(), expected);
        let budget = MemoryBudget::new(1 << 20, 0).unwrap();
        let raw = budget
            .reserve(bytes.capacity(), MemoryClass::Ordinary)
            .unwrap();
        let meter = Meter::new(&budget, usize::MAX);
        let owner = decode(&bytes, &meter).unwrap();
        assert_eq!(*owner, expected);
        let peak = meter.peak.get();
        assert_eq!(budget.used(), raw.bytes() + owner.reserved_bytes());
        assert!(owner.uses_budget(&budget));
        drop(owner);
        drop(raw);
        assert_eq!(budget.used(), 0);

        for limit in [peak, peak - 1] {
            let budget = MemoryBudget::new(limit, 0).unwrap();
            let raw = budget
                .reserve(bytes.capacity(), MemoryClass::Ordinary)
                .unwrap();
            let meter = Meter::new(&budget, usize::MAX);
            let decoded = decode(&bytes, &meter);
            assert_eq!(decoded.is_ok(), limit == peak, "limit={limit} peak={peak}");
            drop(decoded);
            assert_eq!(budget.used(), raw.bytes());
            drop(raw);
            assert_eq!(budget.used(), 0);
        }
        eprintln!("action-schema-pilot raw={} peak={peak}", bytes.len());
    }
}

// Verify the caller's single continuing allowance across preflight, span
// scanning, typed construction and the existing canonical stream comparator.
#[test]
fn real_action_continuing_work_and_byte_allowance_exact_boundary() {
    for expected in sample_actions() {
        let bytes = encode_canonical_cbor(&expected).unwrap();
        let budget = MemoryBudget::new(1 << 20, 0).unwrap();
        let raw = budget
            .reserve(bytes.capacity(), MemoryClass::Ordinary)
            .unwrap();
        let baseline = Meter::new(&budget, usize::MAX);
        let initial_steps = baseline.steps.get();
        let initial_bytes = baseline.bytes.get();
        let owner = decode(&bytes, &baseline).unwrap();
        assert_eq!(*owner, expected);
        let steps = initial_steps - baseline.steps.get();
        let work_bytes = initial_bytes - baseline.bytes.get();
        drop(owner);
        assert_eq!(budget.used(), raw.bytes());
        assert!(steps > 0 && work_bytes > 0);

        for (step_limit, byte_limit, admitted) in [
            (steps, work_bytes, true),
            (steps - 1, work_bytes, false),
            (steps, work_bytes - 1, false),
        ] {
            let meter = Meter::new(&budget, usize::MAX);
            meter.steps.set(step_limit);
            meter.bytes.set(byte_limit);
            let result = decode(&bytes, &meter);
            if admitted {
                assert_eq!(*result.unwrap(), expected);
                assert_eq!((meter.steps.get(), meter.bytes.get()), (0, 0));
                // The next operation on the same meter must not reset work.
                assert!(matches!(decode(&bytes, &meter), Err(Error::Limit)));
            } else {
                assert!(matches!(result, Err(Error::Limit)));
            }
            assert_eq!(budget.used(), raw.bytes());
        }
        drop(raw);
        assert_eq!(budget.used(), 0);
        eprintln!("action-schema-pilot work_steps={steps} work_bytes={work_bytes}");
    }
}

#[test]
fn real_action_cancel_each_poll_and_partial_drop() {
    let expected = sample_actions().into_iter().nth(2).unwrap();
    let bytes = encode_canonical_cbor(&expected).unwrap();
    let budget = MemoryBudget::new(1 << 20, 0).unwrap();
    let raw = budget
        .reserve(bytes.capacity(), MemoryClass::Ordinary)
        .unwrap();
    let meter = Meter::new(&budget, usize::MAX);
    drop(decode(&bytes, &meter).unwrap());
    let polls = meter.polls.get();
    for stop in 1..=polls {
        let meter = Meter::new(&budget, stop);
        assert!(
            matches!(decode(&bytes, &meter), Err(Error::Cancelled)),
            "stop={stop}"
        );
        assert_eq!(budget.used(), raw.bytes(), "stop={stop}");
    }
    drop(raw);
    assert_eq!(budget.used(), 0);
}

#[test]
fn strict_pilot_rejects_duplicate_unknown_truncated_and_uncovered() {
    let expected = sample_actions().into_iter().next().unwrap();
    let bytes = encode_canonical_cbor(&expected).unwrap();
    let budget = MemoryBudget::new(1 << 20, 0).unwrap();
    for end in 0..bytes.len() {
        let meter = Meter::new(&budget, usize::MAX);
        assert!(decode(&bytes[..end], &meter).is_err());
        assert_eq!(budget.used(), 0);
    }
    let meter = Meter::new(&budget, usize::MAX);
    // A valid CBOR map with two identical type keys; not a valid closed record.
    assert!(matches!(
        decode(b"\xa2\x64type\x61x\x64type\x61y", &meter),
        Err(Error::Invalid)
    ));
    let other = Action::BodyAction {
        agent_id: "agent".into(),
        kind: "test".into(),
        payload: serde_json::Value::Null,
    };
    let input = encode_canonical_cbor(&other).unwrap();
    let meter = Meter::new(&budget, usize::MAX);
    assert!(matches!(decode(&input, &meter), Err(Error::Unsupported)));
    assert_eq!(budget.used(), 0);
}

#[path = "action_schema_pilot_consumers.rs"]
mod consumers;
#[path = "action_schema_pilot_inventory.rs"]
mod inventory;
