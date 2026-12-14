//! Prepare all loans before changing any payer. Until the final release,
//! another handshake cannot claim this connection's old header slot.
use super::*;
use bounded_h2::unbuffered::HpackTableBackingTransfer;
use oasis7_transport_storage::AllocationLeaseTransfer;

pub(crate) struct CarrierPhase<'io>(&'io Admission<'io>);

impl Drop for CarrierPhase<'_> {
    fn drop(&mut self) {
        self.0.finish_phase();
    }
}

impl<'io> SlotTraffic<'io, '_> {
    pub(super) fn promote_h1(
        &mut self,
        account: Account,
        metadata: Option<&mut super::super::HeaderBytes<'_>>,
    ) -> io::Result<CarrierPhase<'io>> {
        let signed = metadata
            .map(|bytes| bytes.prepare_transfer(&account))
            .transpose()?;
        self.move_storage(&account)?;
        if let Some(signed) = signed {
            signed.commit();
        }
        self.slot.release_header(account)?;
        Ok(CarrierPhase(self.slot))
    }
}

impl<'io> h2_headers::FirstHeaders<'io, '_> {
    pub(crate) fn promote_upload(&mut self, account: Account) -> io::Result<CarrierPhase<'io>> {
        let slot = self.opening.traffic.slot;
        self.promote_storage(account, None)?;
        Ok(CarrierPhase(slot))
    }

    fn promote_storage(
        &mut self,
        account: Account,
        metadata: Option<&mut super::super::HeaderBytes<'_>>,
    ) -> io::Result<()> {
        let table = self
            .table
            .prepare_backing_transfer(&account)
            .map_err(|_| io::ErrorKind::InvalidData)?;
        let signed = metadata
            .map(|bytes| bytes.prepare_transfer(&account))
            .transpose()?;
        let traffic = &mut self.opening.traffic;
        traffic.move_storage(&account)?;
        table.commit();
        if let Some(signed) = signed {
            signed.commit();
        }
        traffic.slot.release_header(account)
    }
}

impl h2_headers::data::CompletedBody<'_, '_> {
    pub(super) fn promote_read(
        &mut self,
        metadata: &mut super::super::HeaderBytes<'_>,
        account: Account,
    ) -> io::Result<()> {
        self.headers.promote_storage(account, Some(metadata))
    }
}

impl SlotTraffic<'_, '_> {
    fn move_storage(&mut self, account: &Account) -> io::Result<()> {
        let deadline = self.input.deadline;
        let work = |_, _| check_deadline(deadline);
        let denied = io::ErrorKind::OutOfMemory;
        let next = account.try_clone(work).map_err(|_| denied)?;
        let controller = self
            ._controller
            .prepare_transfer(account, work)
            .map_err(|_| denied)?;
        let suffix = match &mut self.state {
            InputState::Buffered(wire, _) => Some(wire.0.prepare_transfer(account)?),
            InputState::Failed => return Err(io::ErrorKind::BrokenPipe.into()),
            _ => None,
        };
        let mut state = self
            .allocator
            .state
            .lock()
            .map_err(|_| io::ErrorKind::InvalidData)?;
        let NativeAccountState { credit, leases, .. } = &mut *state;
        let mut pending: [Option<AllocationLeaseTransfer<'_>>; NATIVE_LEASES] =
            std::array::from_fn(|_| None);
        for (lease, transfer) in leases.iter_mut().zip(&mut pending) {
            if let Some(lease) = lease {
                *transfer = Some(lease.prepare_transfer(account, work).map_err(|_| denied)?);
            }
        }
        check_deadline(deadline)?;
        for transfer in pending.into_iter().flatten() {
            transfer.commit();
        }
        controller.commit();
        if let Some(suffix) = suffix {
            suffix.commit();
        }
        *credit = next;
        Ok(())
    }
}
