//! Meter the original diagnostic before allocating its exact bytes.
use super::paged_actions::PagedActionError;
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation};
use oasis7_world_state::control_page_cbor::ControlPageContext;
use std::fmt::{self, Write};

struct Measure<F> {
    charge: F,
    length: usize,
    error: Option<PagedActionError>,
}

impl<F: FnMut(u64, usize) -> Result<(), PagedActionError>> Write for Measure<F> {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        match (self.charge)(1, text.len()) {
            Ok(()) => match self.length.checked_add(text.len()) {
                Some(length) => {
                    self.length = length;
                    Ok(())
                }
                None => Err(fmt::Error),
            },
            Err(error) => {
                self.error = Some(error);
                Err(fmt::Error)
            }
        }
    }
}

struct Fixed<'a>(&'a mut String);

impl Write for Fixed<'_> {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        if text.len() > self.0.capacity() - self.0.len() {
            return Err(fmt::Error);
        }
        self.0.push_str(text);
        Ok(())
    }
}

pub(super) fn measure(
    args: fmt::Arguments<'_>,
    charge: impl FnMut(u64, usize) -> Result<(), PagedActionError>,
    label: &'static str,
) -> Result<usize, PagedActionError> {
    let mut counter = Measure {
        charge,
        length: 0,
        error: None,
    };
    fmt::write(&mut counter, args).map_err(|_| {
        counter
            .error
            .take()
            .unwrap_or(PagedActionError::Invalid(label))
    })?;
    (counter.charge)(1, counter.length)?;
    Ok(counter.length)
}

pub(super) fn write(
    args: fmt::Arguments<'_>,
    length: usize,
    label: &'static str,
) -> Result<String, PagedActionError> {
    let mut text = String::with_capacity(length);
    if text.capacity() != length {
        return Err(PagedActionError::Invalid(label));
    }
    fmt::write(&mut Fixed(&mut text), args).map_err(|_| PagedActionError::Invalid(label))?;
    Ok(text)
}

pub(super) fn prepare<C: FnMut() -> bool>(
    args: fmt::Arguments<'_>,
    inline_bytes: usize,
    maximum: usize,
    label: &'static str,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<(String, MemoryReservation), PagedActionError> {
    let length = measure(
        args,
        |visits, bytes| {
            ctx.charge_work(
                visits,
                u64::try_from(bytes).map_err(|_| PagedActionError::Invalid(label))?,
            )?;
            Ok(())
        },
        label,
    )?;
    let bytes = inline_bytes
        .checked_add(length)
        .filter(|bytes| *bytes <= maximum)
        .ok_or(PagedActionError::Invalid(label))?;
    let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
    Ok((write(args, length, label)?, fee))
}
