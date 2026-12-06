//! First construction of the original ABI input graph. Caller/origin fields
//! are DATA supplied by the trusted invocation consumer, not authority tokens.
use super::*;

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
    /// Preserve the original module input's self-described canonical CBOR,
    /// including its three-byte tag in the paid output and maximum bound.
    pub fn encode_tick_module_call_input(
        &mut self,
        input: &OwnedTickModuleCallInput,
        maximum: usize,
    ) -> Result<ReservedValue<Vec<u8>>> {
        self.canonical_bytes_prefixed(input.input(), maximum, &[0xd9, 0xd9, 0xf7])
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

#[cfg(test)]
#[path = "module_input_tests.rs"]
mod tests;
