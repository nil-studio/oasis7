//! Start the native allocator and records inside one prepaid header slot.
#[path = "orthogonal_blob_native_read_phase.rs"]
mod read_phase;
use super::super::{AuthorityPayloads, CorsHeaders, Head, HeaderProgress, StagedHead};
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
    allocator: Arc<HeaderNativeAccount>,
    controller: AllocationLease,
    input: &'io mut Timed<'socket>,
    slot: &'io Admission<'io>,
}

enum InputState<'slot> {
    Open,
    Buffered(Tls13WireRecord<'slot>, std::ops::Range<usize>),
    PeerClosed,
    Failed,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum NegotiatedHttp {
    H1,
    H2,
    Other,
}

pub(crate) struct SlotTraffic<'io, 'socket> {
    protocol: NegotiatedHttp,
    head_started: bool,
    state: InputState<'io>,
    traffic: RingTls13Traffic,
    allocator: Arc<HeaderNativeAccount>,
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
            .startup_account()
            .ok_or(SlotError::Storage)?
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
        let connection = send_initial_ring_server_flight(input, slot, profile, allocator.clone())
            .map_err(SlotError::Flight)?;
        Ok(Self {
            connection,
            allocator,
            controller,
            input,
            slot,
        })
    }

    pub(crate) fn finish(self) -> Result<SlotTraffic<'io, 'socket>, SlotError> {
        let mut connection = finish_ring_handshake(self.connection, self.input, self.slot)
            .map_err(SlotError::Input)?;
        let protocol = match connection.native().alpn_protocol() {
            Some(b"http/1.1") => NegotiatedHttp::H1,
            Some(b"h2") => NegotiatedHttp::H2,
            _ => NegotiatedHttp::Other,
        };
        Ok(SlotTraffic {
            protocol,
            head_started: false,
            state: InputState::Open,
            traffic: connection.into_traffic().map_err(SlotError::Tls)?,
            allocator: self.allocator,
            _controller: self.controller,
            input: self.input,
            slot: self.slot,
        })
    }
}

fn record_error(error: RecordReadError) -> io::Error {
    match error {
        RecordReadError::Io(error) => error,
        RecordReadError::Storage => io::ErrorKind::OutOfMemory.into(),
        _ => io::ErrorKind::InvalidData.into(),
    }
}

impl io::Read for SlotTraffic<'_, '_> {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        if output.is_empty() {
            return Ok(0);
        }
        self.consume_input(|bytes| {
            let count = output.len().min(bytes.len());
            output[..count].copy_from_slice(&bytes[..count]);
            count
        })
    }
}

impl<'io> SlotTraffic<'io, '_> {
    /// Keep the body in the same startup-paid slot as its credentials.
    pub(crate) fn presign_buffer(&self, length: u64) -> Result<super::HeaderBytes<'io>, u16> {
        if length == 0 {
            return Err(400);
        }
        if length > 4096 {
            return Err(413);
        }
        let mut buffer = self.slot.buffer(length as usize)?;
        buffer.extend_zeroed(length as usize)?;
        Ok(buffer)
    }

    pub(crate) fn protocol(&self) -> NegotiatedHttp {
        self.protocol
    }

    /// Read one H1 head on this connection. A body in the same TLS record
    /// remains buffered for the upload reader. Never sniff H2 as H1.
    pub(crate) fn read_http_head<'origin>(
        &mut self,
        origins: &'origin [String],
        data: bool,
        cors: &mut CorsHeaders<'origin>,
    ) -> Result<(Head, AuthorityPayloads<'io>), u16> {
        if self.protocol() != NegotiatedHttp::H1 || std::mem::replace(&mut self.head_started, true)
        {
            return Err(400);
        }
        let mut staged = StagedHead::new(origins, data, self.slot);
        loop {
            let mut progress = HeaderProgress::Incomplete;
            let count = self
                .consume_input(|bytes| {
                    let (used, next) = staged.feed(bytes);
                    progress = next;
                    used
                })
                .map_err(|e| match e.kind() {
                    io::ErrorKind::OutOfMemory => 503_u16,
                    io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => 408,
                    _ => 400,
                })?;
            match progress {
                HeaderProgress::Complete => return staged.parse(cors),
                HeaderProgress::TooLarge => return Err(413),
                HeaderProgress::Incomplete if count > 0 => {}
                _ => return Err(400),
            }
        }
    }

    fn consume_input(&mut self, consume: impl FnOnce(&[u8]) -> usize) -> io::Result<usize> {
        loop {
            // All failures are terminal. In particular a TCP EOF cannot
            // silently stand in for an authenticated close_notify.
            match std::mem::replace(&mut self.state, InputState::Failed) {
                InputState::Failed => return Err(io::ErrorKind::BrokenPipe.into()),
                InputState::PeerClosed => {
                    self.state = InputState::PeerClosed;
                    return Ok(0);
                }
                InputState::Buffered(wire, mut range) => {
                    self.input.remaining()?;
                    let count = consume(&wire[range.clone()]);
                    if count > range.len() {
                        return Err(io::ErrorKind::InvalidInput.into());
                    }
                    range.start += count;
                    self.state = if range.is_empty() {
                        InputState::Open
                    } else {
                        InputState::Buffered(wire, range)
                    };
                    return Ok(count);
                }
                InputState::Open => {}
            }
            self.receive_one()?;
        }
    }

    fn receive_one(&mut self) -> io::Result<()> {
        self.state = InputState::Failed;
        let mut wire = PendingTls13Record::next(self.input)
            .map_err(record_error)?
            .ok_or(io::ErrorKind::UnexpectedEof)?
            .read_whole_with_prefix(self.slot, self.traffic.prefix_len())
            .map_err(record_error)?;
        self.state = match self
            .traffic
            .receive(&mut wire)
            .map_err(|_| io::ErrorKind::InvalidData)?
        {
            RingApplicationRecord::Plaintext(range) if !range.is_empty() => {
                InputState::Buffered(wire, range)
            }
            RingApplicationRecord::PeerClosed => InputState::PeerClosed,
            RingApplicationRecord::Control | RingApplicationRecord::Plaintext(_) => {
                InputState::Open
            }
        };
        Ok(())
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
        if matches!(self.state, InputState::Failed) {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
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

#[path = "orthogonal_blob_native_h2_preface.rs"]
mod h2_preface;

#[path = "orthogonal_blob_native_h2_headers.rs"]
pub(crate) mod h2_headers;
#[path = "orthogonal_blob_native_hpack_fields.rs"]
mod hpack_fields;
#[path = "orthogonal_blob_native_hpack_wire.rs"]
mod hpack_wire;

pub(crate) use hpack_fields::Field;
pub(crate) use hpack_wire::PaidHeaderSyntax;

#[path = "orthogonal_blob_native_h2_request.rs"]
mod h2_request;
#[path = "orthogonal_blob_native_h2_request_target.rs"]
mod h2_request_target;

impl SlotTraffic<'_, '_> {
    // dark: #8602
    pub(crate) fn deadline(&self) -> Instant {
        self.input.deadline
    }

    // dark: #8602. A ticket may shorten, never renew, a connection.
    pub(crate) fn restrict_deadline(&mut self, until: Instant) -> io::Result<()> {
        self.input.deadline = self.input.deadline.min(until);
        self.input.remaining().map(|_| ())
    }
}

#[path = "orthogonal_blob_native_h1.rs"]
mod h1;

pub(crate) fn valid_authority(value: &str) -> bool {
    h2_request_target::H2RequestAuthority::parse(value.as_bytes()).is_some()
}
