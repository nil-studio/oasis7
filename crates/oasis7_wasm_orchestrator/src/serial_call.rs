//! Pure ABI conversion for a pre-admitted serial node. The Runtime supplies
//! authenticated descriptors, artifact bytes, effective limits, position and
//! an allocation/work reservation covering all concurrently live buffers.
//! This module neither issues invocation rights nor settles usage.

use crate::{
    BatchRange, CancellationPort, ExecutionBinding, FrozenRows, PortError,
    rule_plan::{
        RuleBatchInputV1, RuleBatchLimitsV1, RuleHashV1, RuleNodeV1, RuleResultExpectationV1,
        RuleWireBoundsV1, RuleWireErrorV1, decode_rule_result_v1, encode_rule_batch_input_v1,
        rule_call_hash_v1, rule_hash_hex_v1,
    },
};
use oasis7_wasm_abi::{
    CanonicalCborAllocator, CanonicalCborStreamContextV1, CanonicalCborStreamError,
    ModuleCallCaller, ModuleCallInput, ModuleCallOrigin, ModuleCallRequest, ModuleContext,
    ModuleLimits, stream_canonical_cbor_v1,
};
use std::{io, sync::Arc};

/// Borrowed from one compiled group and its verified Pure/Domain installation.
/// The caller must check the artifact digest and its authorization even for
/// empty groups. The limits below are the same intersection used for planning.
pub struct SerialCallSite<'a> {
    pub binding: ExecutionBinding,
    pub group_id: &'a str,
    pub node: &'a RuleNodeV1,
    pub time: u64,
    pub journal_height: u64,
    pub world_config_hash: RuleHashV1,
    pub wasm: Arc<[u8]>,
    pub module_limits: &'a ModuleLimits,
    pub effective: &'a RuleBatchLimitsV1,
    pub outputs: &'a [(u64, u64)],
    pub bounds: RuleWireBoundsV1,
}

/// A private pairing between a concrete request and its expected raw result.
/// Consuming this value prevents decoding twice through the same pairing.
/// The host still owns invocation uniqueness, metering and replay protection.
pub struct PreparedSerialCall<'a> {
    request: ModuleCallRequest,
    expected: RuleResultExpectationV1<'a>,
    bounds: RuleWireBoundsV1,
    request_bytes: u64,
}

fn wire_error(error: RuleWireErrorV1) -> PortError {
    match error {
        RuleWireErrorV1::Bounds => PortError::Limit,
        _ => PortError::InvalidData,
    }
}

fn stream_error(error: CanonicalCborStreamError) -> PortError {
    match error {
        CanonicalCborStreamError::Cancelled => PortError::Cancelled,
        CanonicalCborStreamError::ResourceLimited(_) | CanonicalCborStreamError::Io(_) => {
            PortError::Limit
        }
        _ => PortError::InvalidData,
    }
}

fn buffer<T>(count: usize) -> Result<Vec<T>, PortError> {
    let mut values = Vec::new();
    values
        .try_reserve_exact(count)
        .map_err(|_| PortError::Limit)?;
    Ok(values)
}

struct InputWriter {
    bytes: Vec<u8>,
    limit: usize,
}

impl io::Write for InputWriter {
    fn write(&mut self, input: &[u8]) -> io::Result<usize> {
        let len = self.bytes.len();
        let needed = len
            .checked_add(input.len())
            .filter(|&n| n <= self.limit)
            .ok_or(io::ErrorKind::WriteZero)?;
        let capacity = self.bytes.capacity();
        if needed > capacity {
            // Grow on demand. Vec::try_reserve may retain more than the
            // effective input bound even when the encoded bytes fit.
            let target = capacity
                .saturating_mul(2)
                .max(8)
                .max(needed)
                .min(self.limit);
            self.bytes
                .try_reserve_exact(target - len)
                .map_err(|_| io::ErrorKind::OutOfMemory)?;
            if self.bytes.capacity() > self.limit {
                return Err(io::ErrorKind::OutOfMemory.into());
            }
        }
        self.bytes.extend_from_slice(input);
        Ok(input.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl<'a> SerialCallSite<'a> {
    /// Structural checks shared with group entry, before source freezing.
    /// The host separately verifies the installed bytes and their authority.
    pub(crate) fn check_installation(&self) -> Result<(), PortError> {
        let node = self.node;
        let caps = &node.batch_limits;
        let limits = self.effective;
        let module = self.module_limits;
        if node.interface_version != "wasm-1"
            || self.wasm.is_empty()
            || module.max_mem_bytes == 0
            || module.max_gas == 0
            || module.max_emits == 0
            || module.max_call_rate == 0
            || [
                self.group_id,
                &node.node_id,
                &node.system_id,
                &node.instance_id,
                &node.module_id,
                &node.module_version,
            ]
            .iter()
            .any(|id| !(1..=256).contains(&id.len()))
        {
            return Err(PortError::InvalidData);
        }
        if !(1..=caps.rows).contains(&limits.rows)
            || !(1..=caps.batches).contains(&limits.batches)
            || !(1..=caps.input_bytes).contains(&limits.input_bytes)
            || !(1..=caps.request_bytes).contains(&limits.request_bytes)
            || !(1..=caps.output_bytes).contains(&limits.output_bytes)
            || limits.output_bytes > module.max_output_bytes
            || self.wasm.len() as u64 > limits.request_bytes
        {
            return Err(PortError::Limit);
        }
        Ok(())
    }

    fn validate(&self, batch: BatchRange, inputs: &[&[u64]]) -> Result<usize, PortError> {
        self.check_installation()?;
        if batch.rows == 0 || self.node.inputs.len() != inputs.len() {
            return Err(PortError::InvalidData);
        }
        let limits = self.effective;
        if batch.rows > limits.rows {
            return Err(PortError::Limit);
        }
        batch
            .first
            .checked_add(batch.rows - 1)
            .ok_or(PortError::Limit)?;
        let count = usize::try_from(batch.rows).map_err(|_| PortError::Limit)?;
        // A row needs at least one item per value and the row array.
        // Output additionally needs the ordinal and the pair array.
        // The SDK emits the map, five keys, null state and lifecycle, empty effects,
        // output_bytes, the emits array, the emit map and its two keys,
        // kind, then four payload items including the rows array.
        const SDK_ITEMS: usize = 19;
        // Each text already contributes one item header. Add its content
        // and the extra header byte needed for a 64-byte trace.
        const SDK_TEXT: usize = "new_stateeffectsemitstick_lifecycleoutput_byteskindpayload".len()
            + "runtime.rule_result.v1".len()
            + 65;
        let fits = |width: usize, headers: usize, fixed: usize, extra: usize, cap: u64| {
            width
                .checked_add(headers)
                .and_then(|n| n.checked_mul(count))
                .and_then(|n| n.checked_add(fixed))
                .filter(|&n| n <= self.bounds.max_items)
                .and_then(|n| n.checked_add(extra))
                .is_some_and(|n| n <= self.bounds.max_bytes && n as u64 <= cap)
        };
        if !fits(inputs.len(), 1, 6, 0, limits.input_bytes)
            || !fits(
                self.outputs.len(),
                3,
                SDK_ITEMS,
                SDK_TEXT,
                limits.output_bytes,
            )
        {
            return Err(PortError::Limit);
        }
        if inputs.iter().any(|column| column.len() != count)
            || self.outputs.iter().any(|(min, max)| min > max)
        {
            return Err(PortError::InvalidData);
        }
        Ok(count)
    }

    fn input(
        &self,
        batch: BatchRange,
        inputs: &[&[u64]],
        count: usize,
        cancellation: &mut dyn CancellationPort,
    ) -> Result<ModuleCallInput, PortError> {
        let node = self.node;
        let mut rows = buffer(count)?;
        for index in 0..count {
            cancellation.check()?;
            let mut row = buffer(inputs.len())?;
            row.extend(inputs.iter().map(|column| column[index]));
            rows.push(row);
        }
        let action = encode_rule_batch_input_v1(
            &RuleBatchInputV1 {
                group_id: self.group_id.into(),
                node_id: node.node_id.clone(),
                first: batch.first,
                rows,
            },
            RuleWireBoundsV1 {
                max_bytes: self
                    .bounds
                    .max_bytes
                    .min(usize::try_from(self.effective.input_bytes).unwrap_or(usize::MAX)),
                ..self.bounds
            },
        )
        .map_err(wire_error)?;
        let trace = rule_call_hash_v1(
            self.binding.execution,
            self.binding.plan,
            self.time,
            self.journal_height,
            &action,
            self.bounds,
        )
        .map_err(wire_error)?;
        Ok(ModuleCallInput {
            ctx: ModuleContext {
                v: node.interface_version.clone(),
                module_id: node.module_id.clone(),
                trace_id: rule_hash_hex_v1(&trace),
                time: self.time,
                origin: ModuleCallOrigin {
                    kind: "system".into(),
                    id: node.system_id.clone(),
                },
                caller: ModuleCallCaller::System {
                    system_id: node.system_id.clone(),
                },
                limits: self.module_limits.clone(),
                stage: Some("rule_plan_v1".into()),
                world_config_hash: Some(rule_hash_hex_v1(&self.world_config_hash)),
                manifest_hash: Some(rule_hash_hex_v1(&node.module_manifest_hash)),
                journal_height: Some(self.journal_height),
                module_version: Some(node.module_version.clone()),
                module_kind: Some("pure".into()),
                module_role: Some("domain".into()),
            },
            event: None,
            action: Some(action),
            state: None,
        })
    }

    /// Use the host's bounded streaming context for both outer encodings.
    /// Count the full canonical request without copying its WASM byte array.
    /// Retained input capacity is bounded by effective.input_bytes. The host
    /// must still admit overlapping allocations during growth and other scratch.
    pub fn prepare<A, C>(
        &self,
        batch: BatchRange,
        inputs: &[&[u64]],
        context: &mut CanonicalCborStreamContextV1<'_, A, C>,
        cancellation: &mut dyn CancellationPort,
    ) -> Result<PreparedSerialCall<'a>, PortError>
    where
        A: CanonicalCborAllocator,
        C: FnMut() -> bool,
    {
        self.prepare_with_sizing_span(batch, inputs, context, cancellation, || ())
    }

    /// Use a caller-owned diagnostic guard around the full request sizing pass.
    /// The observer receives no request data and cannot supply a length.
    /// The ordinary path uses a zero-sized guard with no clock or shared state.
    pub fn prepare_with_sizing_span<A, C, S>(
        &self,
        batch: BatchRange,
        inputs: &[&[u64]],
        context: &mut CanonicalCborStreamContextV1<'_, A, C>,
        cancellation: &mut dyn CancellationPort,
        begin_sizing: impl FnOnce() -> S,
    ) -> Result<PreparedSerialCall<'a>, PortError>
    where
        A: CanonicalCborAllocator,
        C: FnMut() -> bool,
    {
        self.prepare_with_request_sizing(batch, inputs, context, cancellation, begin_sizing, false)
    }

    /// Benchmark both sizing implementations with the same request and limits.
    pub fn prepare_with_request_sizing<A, C, S>(
        &self,
        batch: BatchRange,
        inputs: &[&[u64]],
        context: &mut CanonicalCborStreamContextV1<'_, A, C>,
        cancellation: &mut dyn CancellationPort,
        begin_sizing: impl FnOnce() -> S,
        measure_artifact: bool,
    ) -> Result<PreparedSerialCall<'a>, PortError>
    where
        A: CanonicalCborAllocator,
        C: FnMut() -> bool,
    {
        cancellation.check()?;
        let rows = self.validate(batch, inputs)?;
        let input = self.input(batch, inputs, rows, cancellation)?;
        let mut writer = InputWriter {
            bytes: Vec::new(),
            limit: usize::try_from(self.effective.input_bytes).unwrap_or(usize::MAX),
        };
        stream_canonical_cbor_v1(&input, context, &mut writer).map_err(stream_error)?;
        let request = ModuleCallRequest {
            module_id: input.ctx.module_id,
            wasm_hash: rule_hash_hex_v1(&self.node.wasm_hash),
            trace_id: input.ctx.trace_id,
            entrypoint: "call".into(),
            input: writer.bytes,
            limits: input.ctx.limits,
            wasm_bytes: self.wasm.clone(),
        };
        let sizing = begin_sizing();
        let request_bytes = if measure_artifact {
            oasis7_wasm_abi::measure_module_call_request_v1(&request, context)
        } else {
            stream_canonical_cbor_v1(&request, context, &mut io::sink())
        }
        .map_err(stream_error)?
        .encoded_bytes;
        drop(sizing);
        if request_bytes > self.effective.request_bytes {
            return Err(PortError::Limit);
        }
        cancellation.check()?;
        let mut bounds = self.bounds;
        bounds.max_bytes = bounds
            .max_bytes
            .min(usize::try_from(self.effective.output_bytes).unwrap_or(usize::MAX));
        Ok(PreparedSerialCall {
            request,
            expected: RuleResultExpectationV1 {
                first: batch.first,
                rows,
                columns: self.outputs,
            },
            bounds,
            request_bytes,
        })
    }
}

/// Single-use owned pairing detached from the borrowed output-range slice so a
/// bounded parallel runner can hold a completed worker call until topological
/// settlement re-supplies the matching [`SerialCallSite`].
pub struct OwnedPreparedSerialCall {
    request: ModuleCallRequest,
    first: u64,
    rows: usize,
    output_arity: usize,
    bounds: RuleWireBoundsV1,
    request_bytes: u64,
}

impl PreparedSerialCall<'_> {
    pub fn request(&self) -> &ModuleCallRequest {
        &self.request
    }

    pub fn request_bytes(&self) -> u64 {
        self.request_bytes
    }

    pub fn into_owned(self) -> OwnedPreparedSerialCall {
        OwnedPreparedSerialCall {
            request: self.request,
            first: self.expected.first,
            rows: self.expected.rows,
            output_arity: self.expected.columns.len(),
            bounds: self.bounds,
            request_bytes: self.request_bytes,
        }
    }

    /// Decode unmodified guest bytes before any ordinary emit publication.
    /// The caller charges actual raw length even on semantic rejection.
    pub fn into_columns(
        self,
        raw: &[u8],
        cancellation: &mut dyn CancellationPort,
    ) -> Result<FrozenRows, PortError> {
        cancellation.check()?;
        let result = decode_rule_result_v1(raw, &self.request, self.expected, self.bounds)
            .map_err(wire_error)?;
        let count = self.expected.rows;
        let width = self.expected.columns.len();
        let mut columns = buffer(width)?;
        for _ in 0..width {
            cancellation.check()?;
            columns.push(buffer(count)?);
        }
        for row in result.rows {
            cancellation.check()?;
            for (column, value) in columns.iter_mut().zip(row) {
                column.push(value);
            }
        }
        cancellation.check()?;
        FrozenRows::try_new(count, columns, count, width)
    }
}

impl OwnedPreparedSerialCall {
    pub fn request(&self) -> &ModuleCallRequest {
        &self.request
    }

    pub fn request_bytes(&self) -> u64 {
        self.request_bytes
    }

    pub fn into_columns(
        self,
        site: &SerialCallSite<'_>,
        raw: &[u8],
        cancellation: &mut dyn CancellationPort,
    ) -> Result<FrozenRows, PortError> {
        if site.outputs.len() != self.output_arity
            || site.node.module_id != self.request.module_id
            || rule_hash_hex_v1(&site.node.wasm_hash) != self.request.wasm_hash
            || site.outputs.iter().any(|(min, max)| min > max)
        {
            return Err(PortError::InvalidData);
        }
        PreparedSerialCall {
            request: self.request,
            expected: RuleResultExpectationV1 {
                first: self.first,
                rows: self.rows,
                columns: site.outputs,
            },
            bounds: self.bounds,
            request_bytes: self.request_bytes,
        }
        .into_columns(raw, cancellation)
    }
}

#[cfg(test)]
mod tests;
