//! Cross-check the real sealed raw transport against its independent CBOR
//! probe. Observe only the parent work callback, never change admission or
//! the child protocol. Fail the test on a different callback sequence.

use super::*;

#[derive(Default)]
struct Transfer {
    diagnostic: bool,
    admitted: bool,
    request: u64,
    first_poll: Option<u128>,
    polls: u64,
    header: Option<u128>,
    buffer: Option<u64>,
    payload: u64,
}

impl Transfer {
    fn record(&mut self, visits: u64, bytes: u64, started: Instant) {
        // See call_to_typed_with_work_v1 and run_shared_response. Exclude
        // diagnostic reservation, allocation and zero-byte work from I/O.
        if !self.diagnostic {
            assert_eq!(visits, 4);
            self.diagnostic = true;
            return;
        }
        assert_eq!(visits, 1);
        if !self.admitted {
            assert_eq!(bytes, 0);
            self.admitted = true;
        } else if self.header.is_some() {
            if let Some(limit) = self.buffer {
                self.payload = self.payload.checked_add(bytes).unwrap();
                assert!(self.payload <= limit);
            } else {
                self.buffer = Some(bytes);
            }
        } else if bytes == 0 {
            assert!(self.request > 0);
            self.first_poll
                .get_or_insert_with(|| started.elapsed().as_nanos());
            self.polls += 1;
        } else if self.first_poll.is_some() {
            // Status byte and big-endian u64 body length.
            assert_eq!(bytes, 9);
            self.header = Some(started.elapsed().as_nanos());
        } else {
            self.request = self.request.checked_add(bytes).unwrap();
        }
    }

    fn finish(&self, request: usize, output: usize, elapsed: u128) -> [u128; 3] {
        assert_eq!(self.request, request as u64);
        assert_eq!(self.buffer, Some(output as u64));
        assert_eq!(self.payload, output as u64);
        let first = self.first_poll.unwrap();
        let header = self.header.unwrap();
        assert!(first <= header && header <= elapsed);
        [first, header - first, elapsed - header]
    }
}

pub(super) fn observe(
    worker: &mut BoundedWorkerSandboxV1<'_, Allocator<'_>>,
    request: &ModuleCallRequest,
    encoded_len: usize,
    index: usize,
) {
    let mut transfer = Transfer::default();
    let mut sink = Sink {
        bytes: Vec::new(),
        calls: 0,
    };
    let started = Instant::now();
    worker
        .call_to_typed_with_work_v1(
            request,
            &mut sink,
            &mut || false,
            &mut |visits, bytes| {
                transfer.record(visits, bytes, started);
                true
            },
        )
        .unwrap();
    let elapsed = started.elapsed().as_nanos();
    assert_eq!(sink.calls, 1);
    assert_eq!(sink.bytes, [0xa0]);
    let [before_poll, waiting, delivery] = transfer.finish(encoded_len, sink.bytes.len(), elapsed);
    // First interval includes request encoding, writes and process spawn.
    // Second includes child execution, polling delays and opening the reply.
    // Third includes the actual header/body reads, sink and cleanup.
    eprintln!(
        "bounded_worker_transport_v1 sealed_fixture=true input_bytes={} index={} request_bytes={} response_header_bytes=9 response_payload_bytes={} polls={} start_to_first_poll_ns={} first_poll_to_header_ns={} header_to_return_ns={} total_ns={} internal_timings=false",
        request.input.len(),
        index,
        transfer.request,
        transfer.payload,
        transfer.polls,
        before_poll,
        waiting,
        delivery,
        elapsed,
    );
}

#[test]
fn transport_counts_each_payload_byte_once_and_excludes_reservations() {
    let mut transfer = Transfer::default();
    let start = Instant::now();
    transfer.record(4, 4096, start);
    for bytes in [0, 9, 5, 0, 0, 9, 6, 2, 4] {
        transfer.record(1, bytes, start);
    }
    let elapsed = start.elapsed().as_nanos();
    let parts = transfer.finish(14, 6, elapsed);
    assert_eq!(parts.iter().sum::<u128>(), elapsed);
    assert_eq!(transfer.polls, 2);
}
