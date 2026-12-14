//! Assemble one canonical BAO chunk from bounded authenticated DATA fragments.
use super::{BlobUpload, CurrentWorld};
use crate::orthogonal_blob_data_http::encoded_length;
use crate::orthogonal_blob_read_http::tls13_input::native_owner::{
    PaidHeaderSyntax,
    h2_headers::{FirstHeaders, data::CompletedBody},
};
use oasis7_client_api::orthogonal_blob_upload::CHUNK_BYTES;
use std::io;

#[derive(Debug)]
struct ChunkRejected(super::BlobError);

impl std::fmt::Display for ChunkRejected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "BAO chunk rejected: {:?}", self.0)
    }
}
impl std::error::Error for ChunkRejected {}

impl BlobUpload<'_> {
    pub(crate) fn carrier_account(&mut self) -> io::Result<oasis7_transport_storage::Account> {
        self.provider.phase_account(&mut self._phase, 32 * 1024)
    }

    /// Consume the admitted permit. No verified prefix, even the final chunk,
    /// is publishable if trailing HEADERS or transport framing subsequently fail.
    // dark: #8602
    pub(crate) fn stage_h2<'io, 'socket>(
        mut self,
        current: &impl CurrentWorld,
        headers: FirstHeaders<'io, 'socket>,
        syntax: &PaidHeaderSyntax,
        content_length: u64,
        mut work: impl FnMut() -> io::Result<()>,
    ) -> io::Result<(Self, CompletedBody<'io, 'socket>)> {
        let total = self.permit.request.request().byte_len;
        if total == 0 || content_length != encoded_length(total) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut body = UploadBody::new(total);
        let completed = self.with_funded_receive(&mut work, |upload, chunk| {
            headers.receive_body(syntax, content_length, |part| {
                body.receive(chunk, part, |payload, proof| {
                    upload
                        .push_chunk(current, payload, proof)
                        .map_err(|e| io::Error::other(ChunkRejected(e)))
                })
            })
        })??;
        if !body.complete() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        work()?;
        Ok((self, completed))
    }
}

#[derive(Clone, Copy)]
enum Part {
    Header(usize),
    Proof(usize),
    Payload(usize),
}

struct UploadBody {
    length: usize,
    index: usize,
    part: Part,
    header: [u8; 8],
    siblings: [[u8; 32]; 14],
}

impl UploadBody {
    fn new(length: u32) -> Self {
        Self {
            length: length as usize,
            index: 0,
            part: Part::Header(0),
            header: [0; 8],
            siblings: [[0; 32]; 14],
        }
    }

    fn capacity(&self) -> usize {
        self.length.min(CHUNK_BYTES)
    }

    fn complete(&self) -> bool {
        self.index == self.length.div_ceil(CHUNK_BYTES)
    }

    fn receive(
        &mut self,
        chunk: &mut [u8],
        mut wire: &[u8],
        mut verify: impl FnMut(&[u8], &[[u8; 32]]) -> io::Result<()>,
    ) -> io::Result<()> {
        if chunk.len() < self.capacity() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let depth = self
            .length
            .div_ceil(CHUNK_BYTES)
            .next_power_of_two()
            .trailing_zeros() as usize;
        if depth > self.siblings.len() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        while !wire.is_empty() {
            if self.complete() {
                return Err(io::ErrorKind::InvalidData.into());
            }
            let size = (self.length - self.index * CHUNK_BYTES).min(CHUNK_BYTES);
            let proof = &mut self.siblings[..depth];
            self.part = match self.part {
                Part::Header(offset) => {
                    let used = copy_part(&mut self.header, offset, &mut wire);
                    if used != self.header.len() {
                        Part::Header(used)
                    } else {
                        let index =
                            u32::from_le_bytes(self.header[..4].try_into().unwrap()) as usize;
                        let len = u32::from_le_bytes(self.header[4..].try_into().unwrap()) as usize;
                        if index != self.index || len != size {
                            return Err(io::ErrorKind::InvalidData.into());
                        }
                        if proof.is_empty() {
                            Part::Payload(0)
                        } else {
                            Part::Proof(0)
                        }
                    }
                }
                Part::Proof(offset) => {
                    let flattened = proof.as_flattened_mut();
                    let used = copy_part(flattened, offset, &mut wire);
                    if used == flattened.len() {
                        Part::Payload(0)
                    } else {
                        Part::Proof(used)
                    }
                }
                Part::Payload(offset) => {
                    let used = copy_part(&mut chunk[..size], offset, &mut wire);
                    if used == size {
                        verify(&chunk[..size], proof)?;
                        self.index += 1;
                        Part::Header(0)
                    } else {
                        Part::Payload(used)
                    }
                }
            };
        }
        Ok(())
    }
}

fn copy_part(destination: &mut [u8], offset: usize, source: &mut &[u8]) -> usize {
    let length = (destination.len() - offset).min(source.len());
    let next = offset + length;
    destination[offset..next].copy_from_slice(&source[..length]);
    *source = &source[length..];
    next
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_proofs_full_chunk_and_short_final_chunk_are_exact() {
        let mut body = UploadBody::new(CHUNK_BYTES as u32 + 3);
        let mut chunk = vec![0; body.capacity()];
        let mut wire = Vec::new();
        for (i, len) in [(0u32, CHUNK_BYTES), (1, 3)] {
            wire.extend_from_slice(&i.to_le_bytes());
            wire.extend_from_slice(&(len as u32).to_le_bytes());
            wire.extend_from_slice(&[i as u8 + 7; 32]);
            wire.resize(wire.len() + len, i as u8 + 1);
        }
        let mut index = 0;
        for part in wire.chunks(13) {
            assert!(!body.complete());
            body.receive(&mut chunk, part, |payload, proof| {
                assert_eq!(proof, &[[index + 7; 32]]);
                assert_eq!(payload.len(), if index == 0 { CHUNK_BYTES } else { 3 });
                assert!(payload.iter().all(|b| *b == index + 1));
                index += 1;
                Ok(())
            })
            .unwrap();
        }
        assert_eq!(index, 2);
        assert!(body.complete());
        assert!(
            body.receive(&mut chunk, &[0], |_, _| unreachable!())
                .is_err()
        );
    }

    #[test]
    fn upload_rejects_wrong_number_size_or_backing_before_delivery() {
        for header in [[1, 0, 0, 0, 1, 0, 0, 0], [0, 0, 0, 0, 2, 0, 0, 0]] {
            assert!(
                UploadBody::new(1)
                    .receive(&mut [0], &header, |_, _| unreachable!())
                    .is_err()
            );
        }
        assert!(
            UploadBody::new(u32::MAX)
                .receive(&mut [], &[0], |_, _| unreachable!())
                .is_err()
        );
    }
}
