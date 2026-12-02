//! Preserve the native window error before the standard I/O adapter erases it.
use std::{cell::Cell, io};
use zstd::stream::raw::{InBuffer, Operation, OutBuffer, WriteBuf};
use zstd::zstd_safe::{DCtx, ResetDirective, is_error_kind, zstd_sys::ZSTD_ErrorCode};

pub(super) struct WindowObserved<'ctx, 'flag> {
    pub context: &'ctx mut DCtx<'static>,
    pub exceeded: &'flag Cell<bool>,
}
impl WindowObserved<'_, '_> {
    fn error(&self, code: usize) -> io::Error {
        if is_error_kind(
            code,
            ZSTD_ErrorCode::ZSTD_error_frameParameter_windowTooLarge,
        ) {
            self.exceeded.set(true);
        }
        io::Error::other(zstd::zstd_safe::get_error_name(code))
    }
}
impl Operation for WindowObserved<'_, '_> {
    fn run<C: WriteBuf + ?Sized>(
        &mut self,
        input: &mut InBuffer<'_>,
        output: &mut OutBuffer<'_, C>,
    ) -> io::Result<usize> {
        self.context
            .decompress_stream(output, input)
            .map_err(|code| self.error(code))
    }
    fn flush<C: WriteBuf + ?Sized>(&mut self, output: &mut OutBuffer<'_, C>) -> io::Result<usize> {
        self.run(&mut InBuffer::around(&[]), output)?;
        Ok(usize::from(output.pos() == output.capacity()))
    }
    fn reinit(&mut self) -> io::Result<()> {
        self.context
            .reset(ResetDirective::SessionOnly)
            .map_err(|code| self.error(code))?;
        Ok(())
    }
    fn finish<C: WriteBuf + ?Sized>(
        &mut self,
        _: &mut OutBuffer<'_, C>,
        finished: bool,
    ) -> io::Result<usize> {
        if finished {
            Ok(0)
        } else {
            Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "incomplete frame",
            ))
        }
    }
}
