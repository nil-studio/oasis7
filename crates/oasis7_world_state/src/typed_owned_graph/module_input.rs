//! First construction of the original ABI input graph. Caller/origin fields
//! are DATA supplied by the trusted invocation consumer, not authority tokens.
use super::*;
use oasis7_proto::memory_budget::ReservedValue;

/// The actual context graph, constructed at its original position before the
/// payload codec. Its original fields drop before their retained reservation.
pub struct OwnedTickModuleContext {
    value: oasis7_wasm_abi::ModuleContext,
    _fee: MemoryReservation,
}
impl OwnedTickModuleContext {
    pub fn context(&self) -> &oasis7_wasm_abi::ModuleContext {
        &self.value
    }
}

/// The original input drops before its fee. Shared access cannot detach any
/// nested string/byte graph. Keep this owner alive through canonical encoding.
pub struct OwnedTickModuleCallInput {
    value: oasis7_wasm_abi::ModuleCallInput,
    _fee: MemoryReservation,
}
impl OwnedTickModuleCallInput {
    pub fn input(&self) -> &oasis7_wasm_abi::ModuleCallInput {
        &self.value
    }
}
impl<C: FnMut() -> bool> ControlPageContext<'_, C> {
    /// Preserve context construction's original place before payload encoding.
    pub fn construct_tick_module_context(
        &mut self,
        parts: ModuleContextParts<'_>,
        maximum: usize,
    ) -> Result<OwnedTickModuleContext> {
        self.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            let children = parts.allocation(
                &mut Work {
                    ctx,
                    fresh_empty_trees: false,
                },
                0,
            )?;
            let fee = reserve(
                ctx,
                add(size_of::<oasis7_wasm_abi::ModuleContext>(), children)?,
                maximum,
            )?;
            Ok(OwnedTickModuleContext {
                value: parts.build(),
                _fee: fee,
            })
        })
    }
    /// Move the already constructed context into the final ABI input. Only the
    /// additional inline root and payload copies need new admission. `maximum`
    /// bounds the final complete graph, including the context's existing fee.
    pub fn complete_tick_module_call_input(
        &mut self,
        mut context: OwnedTickModuleContext,
        event: Option<&[u8]>,
        action: Option<&[u8]>,
        state: Option<&[u8]>,
        maximum: usize,
    ) -> Result<OwnedTickModuleCallInput> {
        self.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            if !context._fee.uses_budget(ctx.memory_budget()) {
                return Err(ControlPageError::Invalid(
                    "module context reservation pools differ",
                ));
            }
            let extra_inline = size_of::<oasis7_wasm_abi::ModuleCallInput>()
                .checked_sub(size_of::<oasis7_wasm_abi::ModuleContext>())
                .ok_or_else(overflow)?;
            let extra = {
                let w = &mut Work {
                    ctx,
                    fresh_empty_trees: false,
                };
                w.visit(0)?;
                // Nesting the existing context under the input adds one depth
                // level. Revisit the generated graph without copying or minting
                // any of its already owned bytes.
                let _ = children::<true, _, _>(&context.value, w, 1)?;
                let bytes = measure_optional_bytes(event, w, 1)?;
                let bytes = add(bytes, measure_optional_bytes(action, w, 1)?)?;
                add(
                    add(bytes, measure_optional_bytes(state, w, 1)?)?,
                    extra_inline,
                )?
            };
            if add(context._fee.bytes(), extra)? > maximum {
                return Err(ValueTreeError::ResourceLimited("typed owned graph allocation").into());
            }
            let mut fee = reserve(ctx, extra, maximum)?;
            fee.merge(&mut context._fee)
                .map_err(ControlPageError::Invalid)?;
            // An exhaustive initializer makes every new ABI field a compile
            // failure here. The existing generated Graph audits all fields;
            // these three payloads use its same optional-byte Parts kernel.
            let value = oasis7_wasm_abi::ModuleCallInput {
                ctx: context.value,
                event: build_optional_bytes(event),
                action: build_optional_bytes(action),
                state: build_optional_bytes(state),
            };
            Ok(OwnedTickModuleCallInput { value, _fee: fee })
        })
    }
    /// Preserve the original module input's self-described canonical CBOR,
    /// including its three-byte tag in the paid output and maximum bound.
    pub fn encode_tick_module_call_input(
        &mut self,
        input: &OwnedTickModuleCallInput,
        maximum: usize,
    ) -> Result<ReservedValue<Vec<u8>>> {
        self.self_described_canonical_bytes(input.input(), maximum)
    }
    /// Measure every generated physical field before any destination child is
    /// built. The root includes all inline context/origin/caller/limits fields;
    /// recursive Parts add only dynamic children, never another inline root.
    pub fn construct_tick_module_call_input(
        &mut self,
        parts: ModuleCallInputParts<'_>,
        maximum: usize,
    ) -> Result<OwnedTickModuleCallInput> {
        self.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            let children = parts.allocation(
                &mut Work {
                    ctx,
                    fresh_empty_trees: false,
                },
                0,
            )?;
            let fee = reserve(
                ctx,
                add(size_of::<oasis7_wasm_abi::ModuleCallInput>(), children)?,
                maximum,
            )?;
            Ok(OwnedTickModuleCallInput {
                value: parts.build(),
                _fee: fee,
            })
        })
    }
}

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "module_input_tests.rs"]
mod tests;
