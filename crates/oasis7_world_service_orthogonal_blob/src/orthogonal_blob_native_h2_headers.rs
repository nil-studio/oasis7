//! First request header block. The connection retains its physical HPACK
//! table. Field fragments are provisional until the complete block succeeds.
use super::{
    super::HeaderBytes, Field, PaidHeaderSyntax, h2_preface::H2Opening,
    hpack_fields::NativeFieldBlock,
};
use bounded_h2::unbuffered::{FRAME_HEADER_BYTES, HPACK_DYNAMIC_TABLE_BYTES, HpackDynamicTable};
use bounded_h2::{Reason, unbuffered::ControlFrame};
use std::io::{self, Read};

#[path = "orthogonal_blob_native_h2_data.rs"]
pub(crate) mod data;

const LIST_LIMIT: usize = 16 * 1024;
const WIRE_LIMIT: usize = 16 * 1024;
const FRAME_LIMIT: usize = 16 * 1024;
type Header = [u8; FRAME_HEADER_BYTES];

pub(crate) struct FirstHeaders<'io, 'socket> {
    pub(crate) opening: H2Opening<'io, 'socket>,
    pub(crate) table: HpackDynamicTable<HeaderBytes<'io>>,
    pub(crate) stream: u32,
    pub(crate) end_stream: bool,
}

impl<'io, 'socket> H2Opening<'io, 'socket> {
    // dark: #8602. Failure drops the entire connection, including any
    // provisional table changes. No caller can resume a partial block.
    pub(crate) fn first_headers(
        self,
        syntax: &PaidHeaderSyntax,
        mut receive: impl FnMut(Field<'_>) -> io::Result<()>,
    ) -> io::Result<FirstHeaders<'io, 'socket>> {
        let slot = self.traffic.slot;
        let mut bytes = syntax.table(slot)?;
        bytes
            .extend_zeroed(HPACK_DYNAMIC_TABLE_BYTES)
            .map_err(|_| io::ErrorKind::OutOfMemory)?;
        let mut table = HpackDynamicTable::new(bytes).map_err(|_| io::ErrorKind::InvalidData)?;
        let mut opening = self;
        let mut last_stream = 0;
        loop {
            let first;
            (opening, first) = opening.next_input()?;
            let stream = stream_id(first);
            let length = u32::from_be_bytes([0, first[0], first[1], first[2]]) as usize;
            match first[3] {
                2 if length == 5 && stream != 0 => {
                    let mut priority = [0; 5];
                    opening.traffic.read_exact(&mut priority)?;
                    let parent =
                        u32::from_be_bytes([priority[0], priority[1], priority[2], priority[3]])
                            & 0x7fff_ffff;
                    if parent == stream {
                        opening.traffic = opening.traffic.send_control(ControlFrame::Reset {
                            stream_id: stream,
                            reason: Reason::PROTOCOL_ERROR,
                        })?;
                    }
                    continue;
                }
                0 if last_stream != 0 && stream == last_stream => {
                    // DATA already in flight at reset still consumes the
                    // connection window, including any padding. We have no
                    // open request yet and refund each full frame immediately.
                    if !discard_reset_data(&mut opening.traffic, first)? {
                        return opening.traffic.reject_opening(Reason::PROTOCOL_ERROR);
                    }
                    if length != 0 {
                        opening.traffic =
                            opening.traffic.send_control(ControlFrame::WindowUpdate {
                                stream_id: 0,
                                increment: length as u32,
                            })?;
                    }
                    continue;
                }
                10..=255 => {
                    // Unknown extensions are opaque only between header blocks.
                    discard_frame(&mut opening.traffic, length)?;
                    continue;
                }
                1 if stream > last_stream && stream & 1 != 0 => {}
                _ => return Err(io::ErrorKind::InvalidData.into()),
            }
            let block = NativeFieldBlock::new(&mut table, syntax.syntax())?;
            if read_block(&mut opening.traffic, first, block, &mut receive)? {
                return Ok(FirstHeaders {
                    opening,
                    table,
                    stream,
                    end_stream: first[4] & 1 != 0,
                });
            }
            // The rejected stream still advances the compression context.
            last_stream = stream;
            opening.traffic = opening.traffic.send_control(ControlFrame::Reset {
                stream_id: stream,
                reason: Reason::PROTOCOL_ERROR,
            })?;
        }
    }
}

fn discard_reset_data(input: &mut impl Read, header: Header) -> io::Result<bool> {
    use bounded_h2::unbuffered::DataFrameHeader;
    let Ok(Some(data)) = DataFrameHeader::read(&header, FRAME_LIMIT) else {
        return Ok(false);
    };
    let length = data.flow_controlled_len();
    let first = if data.is_padded() && length > 0 {
        let mut byte = [0; 1];
        input.read_exact(&mut byte)?;
        Some(byte[0])
    } else {
        None
    };
    if data.body_range(first).is_err() {
        return Ok(false);
    }
    discard_frame(input, length - usize::from(first.is_some()))?;
    Ok(true)
}

fn discard_frame(input: &mut impl Read, mut left: usize) -> io::Result<()> {
    let mut discard = [0; 256];
    while left > 0 {
        let n = left.min(discard.len());
        input.read_exact(&mut discard[..n])?;
        left -= n;
    }
    Ok(())
}

fn stream_id(header: Header) -> u32 {
    u32::from_be_bytes([header[5], header[6], header[7], header[8]]) & 0x7fff_ffff
}

fn read_block(
    input: &mut impl Read,
    first: Header,
    mut block: NativeFieldBlock<'_, '_, '_>,
    mut receive: impl FnMut(Field<'_>) -> io::Result<()>,
) -> io::Result<bool> {
    let mut deliver = true;
    let invalid = io::ErrorKind::InvalidData;
    let stream = stream_id(first);
    if first[3] != 1 || stream & 1 == 0 {
        return Err(invalid.into());
    }
    let mut wire = WIRE_LIMIT;
    let mut list = LIST_LIMIT;
    let mut header = first;
    let mut scratch = [0; 256];
    loop {
        let mut remaining = u32::from_be_bytes([0, header[0], header[1], header[2]]) as usize;
        if remaining > FRAME_LIMIT {
            return Err(invalid.into());
        }
        // Include the wire header so even empty continuation frames cost work.
        wire = wire
            .checked_sub(remaining + FRAME_HEADER_BYTES)
            .ok_or(invalid)?;
        let mut padding = 0;
        if header[3] == 1 {
            if header[4] & 8 != 0 {
                remaining = remaining.checked_sub(1).ok_or(invalid)?;
                input.read_exact(&mut scratch[..1])?;
                padding = usize::from(scratch[0]);
                remaining = remaining.checked_sub(padding).ok_or(invalid)?;
            }
            if header[4] & 32 != 0 {
                remaining = remaining.checked_sub(5).ok_or(invalid)?;
                input.read_exact(&mut scratch[..5])?;
                let parent = u32::from_be_bytes([scratch[0], scratch[1], scratch[2], scratch[3]])
                    & 0x7fff_ffff;
                deliver = parent != stream;
            }
        }
        while remaining > 0 {
            let n = remaining.min(scratch.len());
            input.read_exact(&mut scratch[..n])?;
            block.feed(&scratch[..n], |field| {
                let size = match field {
                    Field::Begin(_) => 32,
                    Field::Name(bytes) | Field::Value(bytes) => bytes.len(),
                    Field::End => 0,
                };
                list = list.checked_sub(size).ok_or(invalid)?;
                if deliver { receive(field) } else { Ok(()) }
            })?;
            remaining -= n;
        }
        input.read_exact(&mut scratch[..padding])?;
        if header[4] & 4 != 0 {
            block.finish()?;
            return Ok(deliver);
        }
        input.read_exact(&mut header)?;
        if header[3] != 9 || stream_id(header) != stream {
            return Err(invalid.into());
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use bounded_h2::unbuffered::HpackHeaderSyntax;
    #[test]
    fn reset_data_checks_padding_before_refunding_connection_credit() {
        let header = |n| [0, 0, n, 0, 8, 0, 0, 0, 1];
        let mut bytes = &[2, 1, 0, 0, 42][..];
        assert!(!discard_reset_data(&mut bytes, header(0)).unwrap());
        assert!(!discard_reset_data(&mut bytes, header(2)).unwrap());
        assert!(discard_reset_data(&mut bytes, header(3)).unwrap());
        assert_eq!(bytes, &[42]);
    }

    // Exercise the same framing reader with the real paid table through
    // the slot fixture. These limits count decoded fields, not wire bytes.
    pub(crate) fn malformed(slot: &super::super::super::Admission<'_>, syntax: &HpackHeaderSyntax) {
        let decode = |header, mut body: &[u8]| {
            let mut bytes = slot.buffer(HPACK_DYNAMIC_TABLE_BYTES).unwrap();
            bytes.extend_zeroed(HPACK_DYNAMIC_TABLE_BYTES).unwrap();
            let mut table = HpackDynamicTable::new(bytes).unwrap();
            let block = NativeFieldBlock::new(&mut table, syntax).unwrap();
            read_block(&mut body, header, block, |_| Ok(()))
        };
        let header = |length: u16, flags: u8| {
            let [hi, lo] = length.to_be_bytes();
            [0, hi, lo, 1, flags, 0, 0, 0, 1]
        };
        // RFC 7541 C.4.1, Huffman-coded www.example.com.
        let encoded = [
            0x82, 0x86, 0x84, 0x41, 0x8c, 0xf1, 0xe3, 0xc2, 0xe5, 0xf2, 0x3a, 0x6b, 0xa0, 0xab,
            0x90, 0xf4, 0xff,
        ];
        decode(header(encoded.len() as u16, 4), &encoded).unwrap();
        assert!(decode(header(3, 4), &[0x41, 0x81, 0xff]).is_err());
        assert!(decode(header(1, 4), &[0x80]).is_err());
        assert!(decode(header(1, 4), &[0x40]).is_err());
        assert!(decode(header(1, 12), &[1]).is_err());
        assert!(!decode(header(5, 36), &[0, 0, 0, 1, 0]).unwrap());
        assert!(decode(header(0, 0), &[0, 0, 0, 0xf0, 0, 0, 0, 0, 1]).is_err());
        assert!(decode(header(0, 0), &[0, 0, 0, 9, 4, 0, 0, 0, 3]).is_err());
        assert!(decode(header(0, 0), &[0, 0, 8, 6, 0, 0, 0, 0, 0]).is_err());
        // Empty CONTINUATIONs consume the wire budget without growing
        // the decoded list. 1820 frame prefixes leave exactly four bytes.
        for payload in [4u8, 5] {
            let mut frames = [0u8, 0, 0, 9, 0, 0, 0, 0, 1].repeat(1818);
            frames.extend_from_slice(&[0, 0, payload, 9, 4, 0, 0, 0, 1]);
            frames.extend(std::iter::repeat_n(0x82, usize::from(payload)));
            assert_eq!(decode(header(0, 0), &frames).is_ok(), payload == 4);
        }
        // Indexed :method GET has a list charge of 32+7+3 per occurrence.
        let count = LIST_LIMIT / 42;
        let repeated = vec![0x82; count + 1];
        decode(header(count as u16, 4), &repeated[..count]).unwrap();
        assert!(decode(header((count + 1) as u16, 4), &repeated).is_err());
    }
}
