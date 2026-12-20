//! Incremental wire framing for the Native HTTP header.

pub(crate) const HEADER_LIMIT: usize = 16_384;
const END: &[u8; 4] = b"\r\n\r\n";
const OVERLAP: [usize; END.len()] = [0, 0, 1, 2];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum HeaderProgress {
    Incomplete,
    Complete,
    InvalidUtf8,
    TooLarge,
}

pub(crate) struct HeaderFraming {
    wire_len: usize,
    matched: usize,
    utf8: Utf8Carry,
    progress: HeaderProgress,
}

impl HeaderFraming {
    pub(crate) fn new() -> Self {
        Self {
            wire_len: 0,
            matched: 0,
            utf8: Utf8Carry::default(),
            progress: HeaderProgress::Incomplete,
        }
    }

    pub(super) fn progress(&self) -> HeaderProgress {
        self.progress
    }

    /// Consumes only the header prefix of a chunk, including its terminator.
    /// The caller retains any same-chunk body. Terminal results are sticky.
    pub(crate) fn feed(&mut self, chunk: &[u8]) -> (usize, HeaderProgress) {
        if self.progress != HeaderProgress::Incomplete {
            return (0, self.progress);
        }

        let input = &chunk[..chunk.len().min(HEADER_LIMIT - self.wire_len)];
        let mut consumed = input.len();
        for (index, &byte) in input.iter().enumerate() {
            while self.matched != 0 && byte != END[self.matched] {
                self.matched = OVERLAP[self.matched - 1];
            }
            self.matched += usize::from(byte == END[self.matched]);
            if self.matched == END.len() {
                consumed = index + 1;
                break;
            }
        }
        self.utf8.feed(&input[..consumed]);
        self.wire_len += consumed;
        self.progress = if self.matched == END.len() {
            if self.utf8.complete() {
                HeaderProgress::Complete
            } else {
                HeaderProgress::InvalidUtf8
            }
        } else if self.wire_len == HEADER_LIMIT {
            HeaderProgress::TooLarge
        } else {
            HeaderProgress::Incomplete
        };
        (consumed, self.progress)
    }
}

/// Keeps only an unfinished scalar across chunks. Remember malformed bytes
/// without rejecting early, so wire framing and transport errors stay first.
#[derive(Default)]
struct Utf8Carry {
    tail: [u8; 4],
    len: usize,
    invalid: bool,
}

impl Utf8Carry {
    fn feed(&mut self, mut input: &[u8]) {
        if self.invalid {
            return;
        }
        while self.len != 0 {
            let Some((&byte, rest)) = input.split_first() else {
                return;
            };
            self.tail[self.len] = byte;
            self.len += 1;
            input = rest;
            match std::str::from_utf8(&self.tail[..self.len]) {
                Ok(_) => self.len = 0,
                Err(error) if error.error_len().is_none() => {}
                Err(_) => {
                    self.invalid = true;
                    return;
                }
            }
        }
        if let Err(error) = std::str::from_utf8(input) {
            if error.error_len().is_none() {
                // An incomplete UTF-8 suffix has at most three bytes.
                let tail = &input[error.valid_up_to()..];
                self.tail[..tail.len()].copy_from_slice(tail);
                self.len = tail.len();
            } else {
                self.invalid = true;
            }
        }
    }

    fn complete(&self) -> bool {
        !self.invalid && self.len == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delimiter_and_utf8_are_fragment_independent_and_leave_the_body() {
        let head = "POST /v1/blobs HTTP/1.1\r\nX-Test: \u{80}€🚀\r\r\nHost: localhost\r\n\r\n";
        let body = b"\xff\x80\r\n\r\nmore body";
        let mut wire = head.as_bytes().to_vec();
        wire.extend_from_slice(body);
        for split in 0..=wire.len() {
            let mut framing = HeaderFraming::new();
            let (first, before) = framing.feed(&wire[..split]);
            assert_eq!(first, split.min(head.len()), "split {split}");
            assert_eq!(
                before,
                if split < head.len() {
                    HeaderProgress::Incomplete
                } else {
                    HeaderProgress::Complete
                },
                "split {split}"
            );
            let (second, after) = framing.feed(&wire[split..]);
            assert_eq!(after, HeaderProgress::Complete, "split {split}");
            assert_eq!(&wire[first + second..], body, "split {split}");
            assert_eq!(framing.feed(body), (0, HeaderProgress::Complete));
        }
    }

    #[test]
    fn incremental_utf8_matches_whole_header_validation() {
        let payloads: &[&[u8]] = &[
            b"ok",
            b"\xe0\xa0\x80\xed\x9f\xbf\xf4\x8f\xbf\xbf",
            b"\xff",
            b"\xc3(",
            b"\xe0\x80\x80",
            b"\xed\xa0\x80",
            b"\xf4\x90\x80\x80",
            b"\xe2\x82",
        ];
        for payload in payloads {
            let expected = if std::str::from_utf8(payload).is_ok() {
                HeaderProgress::Complete
            } else {
                HeaderProgress::InvalidUtf8
            };
            let mut wire = b"Header: ".to_vec();
            wire.extend_from_slice(payload);
            wire.extend_from_slice(END);
            for width in 1..=wire.len() {
                let mut framing = HeaderFraming::new();
                let mut total = 0;
                for chunk in wire.chunks(width) {
                    let (consumed, progress) = framing.feed(chunk);
                    total += consumed;
                    assert_eq!(consumed, chunk.len());
                    assert_eq!(
                        progress,
                        if total < wire.len() {
                            HeaderProgress::Incomplete
                        } else {
                            expected
                        },
                        "payload {payload:?}, width {width}"
                    );
                }
                assert_eq!(framing.feed(b"body"), (0, expected));
            }
        }
    }

    #[test]
    fn exact_ceiling_includes_terminator_and_oversize_precedes_utf8() {
        let mut wire = vec![b'x'; HEADER_LIMIT - END.len()];
        wire.extend_from_slice(END);
        wire.extend_from_slice(b"body");
        for split in HEADER_LIMIT - END.len()..=HEADER_LIMIT {
            let mut framing = HeaderFraming::new();
            let (first, _) = framing.feed(&wire[..split]);
            let (second, progress) = framing.feed(&wire[split..]);
            assert_eq!(progress, HeaderProgress::Complete);
            assert_eq!(first + second, HEADER_LIMIT);
            assert_eq!(&wire[first + second..], b"body");
        }

        // Shift the terminator one byte past the ceiling and put malformed
        // Unicode well before it. Neither may turn the length error into 400.
        wire.insert(0, 0xff);
        let mut framing = HeaderFraming::new();
        assert_eq!(framing.feed(&wire[..1]), (1, HeaderProgress::Incomplete));
        assert_eq!(
            framing.feed(&wire[1..]),
            (HEADER_LIMIT - 1, HeaderProgress::TooLarge)
        );
        assert_eq!(
            framing.feed(&wire[HEADER_LIMIT..]),
            (0, HeaderProgress::TooLarge)
        );
    }
}
