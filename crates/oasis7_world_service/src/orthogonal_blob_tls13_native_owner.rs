//! Keep the native allocator and every record inside one prepaid header slot.
use super::{
    Admission, InitialRingServerFlightError, PendingTls13Record, RecordReadError,
    RingClientHelloReadError, Timed, Tls13WireRecord, finish_ring_handshake,
    send_initial_ring_server_flight,
};
use bounded_rustls::server::{
    RingApplicationRecord, RingBackingError, RingServerAllocation, RingTls13ServerConnection,
    RingTls13ServerProfile, RingTls13Traffic,
};
use oasis7_transport_storage::{Account, AllocationLease};
use std::{
    alloc::Layout,
    io,
    sync::{Arc, Mutex, atomic::AtomicUsize},
    time::Instant,
};

// Permit the previous and next TLS states, their wrapper, both record keys,
// the span table and the two temporary key-exchange copies in one transition.
const NATIVE_LEASES: usize = 8;
struct HeaderNativeAccount {
    state: Mutex<NativeAccountState>,
}

struct NativeAccountState {
    credit: Account,
    deadline: Instant,
    leases: [Option<AllocationLease>; NATIVE_LEASES],
}

// The pinned Linux std Arc stores two counters followed by the aligned payload.
#[repr(C)]
struct NativeAccountAllocation {
    strong: AtomicUsize,
    weak: AtomicUsize,
    data: HeaderNativeAccount,
}

fn check_deadline(deadline: Instant) -> io::Result<()> {
    if Instant::now() >= deadline {
        return Err(io::ErrorKind::TimedOut.into());
    }
    Ok(())
}

impl RingServerAllocation for HeaderNativeAccount {
    fn acquire(&self, layout: Layout) -> Result<usize, RingBackingError> {
        let mut state = self.state.lock().map_err(|_| RingBackingError::Denied)?;
        let token = state
            .leases
            .iter()
            .position(Option::is_none)
            .ok_or(RingBackingError::Denied)?;
        let lease = state
            .credit
            .acquire(layout, |_, _| check_deadline(state.deadline))
            .map_err(|_| RingBackingError::Denied)?;
        state.leases[token] = Some(lease);
        Ok(token)
    }

    fn release(&self, token: usize) {
        let lease = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .leases
            .get_mut(token)
            .and_then(Option::take);
        drop(lease);
    }
}

#[derive(Debug)]
pub(crate) enum SlotError {
    Storage,
    Flight(InitialRingServerFlightError),
    Input(RingClientHelloReadError),
    Tls(bounded_rustls::Error),
}

// Drop the connection and its last allocator reference before refunding
// the controller. Neither can be detached from the admission by a caller.
pub(crate) struct SlotHandshake<'profile, 'io, 'socket> {
    connection: RingTls13ServerConnection<'profile>,
    controller: AllocationLease,
    input: &'io mut Timed<'socket>,
    slot: &'io Admission<'io>,
}

pub(crate) struct SlotTraffic<'io, 'socket> {
    traffic: RingTls13Traffic,
    _controller: AllocationLease,
    input: &'io mut Timed<'socket>,
    slot: &'io Admission<'io>,
}

impl<'profile, 'io, 'socket> SlotHandshake<'profile, 'io, 'socket> {
    pub(crate) fn start(
        input: &'io mut Timed<'socket>,
        slot: &'io Admission<'io>,
        profile: &'profile RingTls13ServerProfile,
    ) -> Result<Self, SlotError> {
        let deadline = input.deadline;
        let work = |_, _| check_deadline(deadline);
        let credit = slot
            .native_account()
            .try_clone(work)
            .map_err(|_| SlotError::Storage)?;
        let controller = credit
            .acquire(Layout::new::<NativeAccountAllocation>(), work)
            .map_err(|_| SlotError::Storage)?;
        let allocator = Arc::new(HeaderNativeAccount {
            state: Mutex::new(NativeAccountState {
                credit,
                deadline,
                leases: std::array::from_fn(|_| None),
            }),
        });
        let connection = send_initial_ring_server_flight(input, slot, profile, allocator)
            .map_err(SlotError::Flight)?;
        Ok(Self {
            connection,
            controller,
            input,
            slot,
        })
    }

    pub(crate) fn finish(self) -> Result<SlotTraffic<'io, 'socket>, SlotError> {
        let connection = finish_ring_handshake(self.connection, self.input, self.slot)
            .map_err(SlotError::Input)?;
        Ok(SlotTraffic {
            traffic: connection.into_traffic().map_err(SlotError::Tls)?,
            _controller: self.controller,
            input: self.input,
            slot: self.slot,
        })
    }
}

impl SlotTraffic<'_, '_> {
    /// A read error ends this connection. The returned wire holds its
    /// admission until the caller finishes consuming the plaintext range.
    pub(crate) fn read_record(
        &mut self,
    ) -> Result<(Tls13WireRecord<'_>, RingApplicationRecord), SlotError> {
        let mut read = || -> Result<_, RecordReadError> {
            PendingTls13Record::next(self.input)?
                .ok_or_else(|| RecordReadError::Io(io::ErrorKind::UnexpectedEof.into()))?
                .read_whole_with_prefix(self.slot, self.traffic.prefix_len())
        };
        let mut wire = read().map_err(|error| SlotError::Input(error.into()))?;
        let record = self.traffic.receive(&mut wire).map_err(SlotError::Tls)?;
        Ok((wire, record))
    }
}

// Space for the record header, inner content type, tag, and a pending
// KeyUpdate response ahead of the application or close record.
const REPLY_OVERHEAD: usize = 64;
const REPLY_CHUNK: usize = 1024;

impl SlotTraffic<'_, '_> {
    /// Consume the state on failure. A partial TCP write cannot be retried
    /// with the same record sequence number.
    pub(crate) fn write_application(mut self, bytes: &[u8]) -> io::Result<Self> {
        for chunk in bytes.chunks(REPLY_CHUNK) {
            self.send_record(Some(chunk))?;
        }
        Ok(self)
    }

    pub(crate) fn close(mut self) -> io::Result<()> {
        let result = self.send_record(None);
        let shutdown = self.input.socket.shutdown(std::net::Shutdown::Write);
        result.and(shutdown)
    }

    fn send_record(&mut self, application: Option<&[u8]>) -> io::Result<()> {
        use std::io::Write;
        self.input.remaining()?;
        let capacity = application.map_or(0, <[u8]>::len) + REPLY_OVERHEAD;
        let mut wire = self
            .slot
            .buffer(capacity)
            .map_err(|_| io::ErrorKind::OutOfMemory)?;
        wire.extend_zeroed(capacity)
            .map_err(|_| io::ErrorKind::OutOfMemory)?;
        let length = match application {
            Some(chunk) => self.traffic.write(chunk, &mut wire),
            None => self.traffic.close_notify(&mut wire),
        }
        .map_err(|_| io::ErrorKind::InvalidData)?;
        self.input.write_all(&wire[..length])?;
        self.input.remaining()?;
        Ok(())
    }
}
