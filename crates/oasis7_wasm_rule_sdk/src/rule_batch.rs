//! Guest-only rule batch helpers. Host validation remains authoritative.
use alloc::{string::String, vec, vec::Vec};
use oasis7_wasm_sdk::wire::{ModuleCallInput, ModuleEmit, ModuleOutput};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuleBatchError {
    Bounds,
    Shape,
    Binding,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleBatch {
    pub group_id: String,
    pub node_id: String,
    pub first: u64,
    pub rows: Vec<Vec<u64>>,
    trace: String,
}

struct Reader<'a> {
    bytes: &'a [u8],
    items: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, count: usize) -> Result<&'a [u8], RuleBatchError> {
        let (head, tail) = self
            .bytes
            .split_at_checked(count)
            .ok_or(RuleBatchError::Shape)?;
        self.bytes = tail;
        Ok(head)
    }

    fn head(&mut self, major: u8) -> Result<u64, RuleBatchError> {
        self.items = self.items.checked_sub(1).ok_or(RuleBatchError::Bounds)?;
        let tag = self.take(1)?[0];
        if tag >> 5 != major {
            return Err(RuleBatchError::Shape);
        }
        let (width, minimum) = match tag & 31 {
            value @ 0..=23 => return Ok(value.into()),
            24 => (1, 24),
            25 => (2, 256),
            26 => (4, 65536),
            27 => (8, 4294967296),
            _ => return Err(RuleBatchError::Shape),
        };
        let mut value = 0_u64;
        for byte in self.take(width)? {
            value = (value << 8) | u64::from(*byte);
        }
        if value < minimum {
            return Err(RuleBatchError::Shape);
        }
        Ok(value)
    }

    fn len(&mut self, major: u8) -> Result<usize, RuleBatchError> {
        usize::try_from(self.head(major)?).map_err(|_| RuleBatchError::Bounds)
    }

    fn id(&mut self) -> Result<String, RuleBatchError> {
        let len = self.len(3)?;
        if !(1..=256).contains(&len) {
            return Err(RuleBatchError::Bounds);
        }
        let text = core::str::from_utf8(self.take(len)?).map_err(|_| RuleBatchError::Shape)?;
        Ok(String::from(text))
    }

    fn list<T>(
        &mut self,
        decode: impl Fn(&mut Self) -> Result<T, RuleBatchError>,
    ) -> Result<Vec<T>, RuleBatchError> {
        let len = self.len(4)?;
        if len > self.items || len > self.bytes.len() {
            return Err(RuleBatchError::Bounds);
        }
        let mut out = Vec::new();
        out.try_reserve_exact(len)
            .map_err(|_| RuleBatchError::Bounds)?;
        for _ in 0..len {
            out.push(decode(self)?);
        }
        Ok(out)
    }
}

/// Read the rule-plan action slot, never ordinary player action or private state.
/// The limits are supplied by the guest's own configuration.
pub fn decode_rule_batch(
    input: &ModuleCallInput,
    max_bytes: usize,
    max_items: usize,
) -> Result<RuleBatch, RuleBatchError> {
    if input.ctx.stage.as_deref() != Some("rule_plan_v1")
        || input.event.is_some()
        || input.state.is_some()
    {
        return Err(RuleBatchError::Binding);
    }
    let trace = input
        .ctx
        .trace_id
        .as_deref()
        .ok_or(RuleBatchError::Binding)?;
    if trace.len() != 64
        || !trace
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(RuleBatchError::Binding);
    }
    let bytes = input.action.as_deref().ok_or(RuleBatchError::Binding)?;
    if bytes.len() > max_bytes {
        return Err(RuleBatchError::Bounds);
    }
    let mut r = Reader {
        bytes,
        items: max_items,
    };
    if r.len(4)? != 5 || r.head(0)? != 1 {
        return Err(RuleBatchError::Shape);
    }
    let group_id = r.id()?;
    let node_id = r.id()?;
    let first = r.head(0)?;
    let rows = r.list(|r| r.list(|r| r.head(0)))?;
    let first_row = rows.first().ok_or(RuleBatchError::Shape)?;
    if !r.bytes.is_empty() || rows.iter().any(|row| row.len() != first_row.len()) {
        return Err(RuleBatchError::Shape);
    }
    first
        .checked_add((rows.len() - 1) as u64)
        .ok_or(RuleBatchError::Bounds)?;
    Ok(RuleBatch {
        group_id,
        node_id,
        first,
        rows,
        trace: String::from(trace),
    })
}

/// Construct the single private result emit in original row order. No state,
/// effect, wakeup or additional event is produced by this helper.
pub fn rule_batch_output(
    batch: &RuleBatch,
    rows: Vec<Vec<u64>>,
    output_columns: usize,
) -> Result<ModuleOutput, RuleBatchError> {
    if batch.rows.is_empty()
        || rows.len() != batch.rows.len()
        || rows.iter().any(|row| row.len() != output_columns)
    {
        return Err(RuleBatchError::Shape);
    }
    let mut values = Vec::new();
    values
        .try_reserve_exact(rows.len())
        .map_err(|_| RuleBatchError::Bounds)?;
    for (index, row) in rows.into_iter().enumerate() {
        let ordinal = batch
            .first
            .checked_add(index as u64)
            .ok_or(RuleBatchError::Bounds)?;
        values.push(serde_json::json!([ordinal, row]));
    }
    Ok(ModuleOutput {
        new_state: None,
        effects: vec![],
        emits: vec![ModuleEmit {
            kind: String::from("runtime.rule_result.v1"),
            payload: serde_json::json!([1, batch.trace, values]),
        }],
        tick_lifecycle: None,
        output_bytes: 0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use oasis7_wasm_sdk::wire::ModuleContext;

    fn input() -> ModuleCallInput {
        ModuleCallInput {
            ctx: ModuleContext {
                module_id: "m".into(),
                time: 0,
                trace_id: Some("a".repeat(64)),
                stage: Some("rule_plan_v1".into()),
                world_config_hash: None,
                manifest_hash: None,
                journal_height: None,
                module_version: None,
                module_kind: None,
                module_role: None,
            },
            event: None,
            state: None,
            action: Some(vec![
                0x85, 1, 0x61, b'g', 0x61, b'n', 0, 0x82, 0x81, 23, 0x81, 0x18, 24,
            ]),
        }
    }

    #[test]
    fn shared_abi_batch_vector_and_private_result() {
        let request = input();
        let batch = decode_rule_batch(&request, 1024, 1024).unwrap();
        assert_eq!(batch.rows, vec![vec![23], vec![24]]);
        let result = rule_batch_output(&batch, vec![vec![5], vec![6]], 1).unwrap();
        assert_eq!(
            result.emits[0].payload,
            serde_json::json!([1, "a".repeat(64), [[0, [5]], [1, [6]]]])
        );
        assert!(result.effects.is_empty());
        assert!(result.new_state.is_none());
        assert!(result.tick_lifecycle.is_none());
        assert!(rule_batch_output(&batch, vec![vec![5]], 1).is_err());
    }

    #[test]
    fn host_and_guest_interoperate_on_exact_wire_bytes() {
        use oasis7_wasm_abi::{
            ModuleCallRequest, ModuleLimits,
            rule_plan::{
                RuleBatchInputV1, RuleResultExpectationV1, RuleWireBoundsV1, decode_rule_result_v1,
                encode_rule_batch_input_v1,
            },
        };
        let bounds = RuleWireBoundsV1 {
            max_bytes: 4096,
            max_items: 4096,
        };
        let mut guest_request = input();
        let host_batch = RuleBatchInputV1 {
            group_id: "g".into(),
            node_id: "n".into(),
            first: 255,
            rows: vec![vec![23, 24], vec![255, 256], vec![0, u64::MAX]],
        };
        guest_request.action = Some(encode_rule_batch_input_v1(&host_batch, bounds).unwrap());
        let batch = decode_rule_batch(&guest_request, bounds.max_bytes, bounds.max_items).unwrap();
        assert_eq!(batch.first, host_batch.first);
        assert_eq!(batch.rows, host_batch.rows);
        let result = rule_batch_output(&batch, vec![vec![5], vec![6], vec![u64::MAX]], 1).unwrap();
        let raw = oasis7_wasm_sdk::wire::encode_output(result);
        let host_request = ModuleCallRequest {
            module_id: "m".into(),
            wasm_hash: "fixture".into(),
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
        let decoded = decode_rule_result_v1(
            &raw,
            &host_request,
            RuleResultExpectationV1 {
                first: 255,
                rows: 3,
                columns: &[(0, u64::MAX)],
            },
            bounds,
        )
        .unwrap();
        assert_eq!(decoded.rows, vec![vec![5], vec![6], vec![u64::MAX]]);
        assert_eq!(decoded.actual_output_bytes, raw.len() as u64);
    }

    #[test]
    fn rejects_invalid_binding_and_noncanonical_data() {
        let mut request = input();
        assert!(decode_rule_batch(&request, 12, 1024).is_err());
        assert!(decode_rule_batch(&request, 1024, 2).is_err());
        request.state = Some(vec![]);
        assert_eq!(
            decode_rule_batch(&request, 1024, 1024),
            Err(RuleBatchError::Binding)
        );
        request.state = None;
        request.action.as_mut().unwrap().splice(9..10, [0x18, 23]);
        assert!(decode_rule_batch(&request, 1024, 1024).is_err());
    }
}
