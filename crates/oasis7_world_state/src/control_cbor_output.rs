//! Shared exact-capacity output; serializers retain their own wire order.
use super::*;

pub(super) struct PaidBytes {
    value: Vec<u8>,
    maximum: usize,
    fee: MemoryReservation,
}
impl PaidBytes {
    pub(super) fn new(memory: &MemoryBudget, length: usize) -> Result<Self> {
        let bytes = length
            .checked_add(std::mem::size_of::<Vec<u8>>())
            .ok_or(ControlPageError::Invalid("CBOR output size"))?;
        let fee = memory.reserve(bytes, MemoryClass::Ordinary)?;
        let value = Vec::with_capacity(length);
        if value.capacity() > length {
            return Err(ControlPageError::Invalid("CBOR output capacity"));
        }
        Ok(Self {
            value,
            maximum: length,
            fee,
        })
    }
    // The enclosing producer already admitted the entire output. Check this
    // fixed prefix without allocating an io/serde diagnostic on a bound error.
    pub(super) fn append_prefix(&mut self, prefix: &[u8]) -> Result<()> {
        if !self.value.is_empty() || prefix.len() > self.maximum {
            return Err(ControlPageError::Invalid("CBOR output prefix"));
        }
        self.value.extend_from_slice(prefix);
        Ok(())
    }
    pub(super) fn len(&self) -> usize {
        self.value.len()
    }
    pub(super) fn finish(self) -> ReservedValue<Vec<u8>> {
        self.fee.retain(self.value)
    }
}
impl Write for PaidBytes {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > self.maximum.saturating_sub(self.value.len()) {
            return Err(io::Error::other("CBOR output changed"));
        }
        self.value.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

struct RawWriter<'a, 'io, C> {
    ctx: &'a mut ControlPageContext<'io, C>,
    output: Option<&'a mut PaidBytes>,
    maximum: usize,
    length: usize,
    first: Option<ControlPageError>,
}
impl<C: FnMut() -> bool> Write for RawWriter<'_, '_, C> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let result = self.ctx.charge_work(1, bytes.len() as u64).and_then(|()| {
            let length = self
                .length
                .checked_add(bytes.len())
                .ok_or(ControlPageError::Invalid("serde CBOR length"))?;
            if length > self.maximum {
                return Err(ValueTreeError::ResourceLimited("serde CBOR output bound").into());
            }
            self.length = length;
            Ok(())
        });
        if let Err(error) = result {
            if self.first.is_none() {
                self.first = Some(error);
            }
            return Err(io::Error::other("serde CBOR output stopped"));
        }
        if let Some(output) = &mut self.output {
            output.write_all(bytes)?;
        }
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
fn raw<T: Serialize + ?Sized, C: FnMut() -> bool>(
    ctx: &mut ControlPageContext<'_, C>,
    value: &T,
    maximum: usize,
    output: Option<&mut PaidBytes>,
) -> Result<usize> {
    let mut writer = RawWriter {
        ctx,
        output,
        maximum,
        length: 0,
        first: None,
    };
    // The extra borrowed reference satisfies to_writer's outer Sized bound;
    // Serde delegates to the same value without a wrapper or different wire.
    let result = serde_cbor::to_writer(&mut writer, &value);
    if let Some(error) = writer.first {
        return Err(error);
    }
    result?;
    Ok(writer.length)
}
impl<C: FnMut() -> bool> ControlPageContext<'_, C> {
    /// Raw serde-CBOR DATA, preserving struct declaration order and the old
    /// codec. Typed source validation remains with the actual message caller.
    /// Both passes debit this same work; no canonical grammar is substituted.
    pub fn serde_cbor_bytes<T: Serialize + ?Sized>(
        &mut self,
        value: &T,
        maximum: usize,
    ) -> Result<ReservedValue<Vec<u8>>> {
        self.run(|ctx| {
            action_reader::qualify_allocations()?;
            let length = raw(ctx, value, maximum, None)?;
            let mut output = PaidBytes::new(ctx.memory, length)?;
            let actual = raw(ctx, value, length, Some(&mut output))?;
            if actual != length || output.len() != length {
                return Err(ControlPageError::Invalid("serde CBOR output changed"));
            }
            Ok(output.finish())
        })
    }
}
