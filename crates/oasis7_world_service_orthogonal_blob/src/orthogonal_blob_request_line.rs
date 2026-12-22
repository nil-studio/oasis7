//! Native request line parser that retains only a bounded token and route.

use super::is_lower_hex;
use oasis7_client_api::{
    orthogonal_blob_upload::UPLOAD_PATH, orthogonal_control::PRESIGN_PATH,
    orthogonal_response::ControlKind, world_service::VIEW_PATH,
};

const READ_PREFIX: &[u8] = b"/v1/blobs/";
const CID_HEX_BYTES: usize = 64;
pub(super) const MAX_TOKEN_BYTES: usize = READ_PREFIX.len() + CID_HEX_BYTES;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BlobMethod {
    Get,
    Post,
    Options,
    Other,
}

impl BlobMethod {
    pub(super) fn from_token(token: &[u8]) -> Self {
        match token {
            b"GET" => Self::Get,
            b"POST" => Self::Post,
            b"OPTIONS" => Self::Options,
            _ => Self::Other,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BlobRoute {
    Read([u8; 32]),
    Presign,
    Upload,
    Resume,
    Intent,
    Register,
    Revoke,
    Authority,
    View,
    Other,
}

impl BlobRoute {
    #[cfg(target_os = "linux")]
    pub(crate) fn is_control(self) -> bool {
        matches!(
            self,
            Self::Resume
                | Self::Intent
                | Self::Register
                | Self::Revoke
                | Self::Authority
                | Self::View
        )
    }

    pub(super) fn from_token(token: &[u8]) -> Self {
        if token == PRESIGN_PATH.as_bytes() {
            return Self::Presign;
        }
        if token == UPLOAD_PATH.as_bytes() {
            return Self::Upload;
        }
        if token == b"/v1/sessions/resume" {
            return Self::Resume;
        }
        if token == b"/v1/intents" {
            return Self::Intent;
        }
        if token == ControlKind::Register.path().as_bytes() {
            return Self::Register;
        }
        if token == ControlKind::Revoke.path().as_bytes() {
            return Self::Revoke;
        }
        if token == ControlKind::Authority.path().as_bytes() {
            return Self::Authority;
        }
        if token == VIEW_PATH.as_bytes() {
            return Self::View;
        }
        match parse_cid(token) {
            Some(cid) => Self::Read(cid),
            None => Self::Other,
        }
    }
}

fn parse_cid(token: &[u8]) -> Option<[u8; 32]> {
    let digits: &[u8; CID_HEX_BYTES] = token.strip_prefix(READ_PREFIX)?.try_into().ok()?;
    if !is_lower_hex(digits) {
        return None;
    }
    let mut cid = [0; 32];
    hex::decode_to_slice(digits, &mut cid).ok()?;
    Some(cid)
}

enum Part {
    Method,
    Path,
    Version,
    Invalid,
}

pub(super) struct RequestLine {
    part: Part,
    method: BlobMethod,
    route: BlobRoute,
    token: [u8; MAX_TOKEN_BYTES],
    len: usize,
}

impl RequestLine {
    pub(super) fn new() -> Self {
        Self {
            part: Part::Method,
            method: BlobMethod::Other,
            route: BlobRoute::Other,
            token: [0; MAX_TOKEN_BYTES],
            len: 0,
        }
    }

    pub(super) fn feed(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            if byte == b' ' {
                let token = self.token.get(..self.len).unwrap_or_default();
                self.part = match self.part {
                    Part::Method => {
                        self.method = BlobMethod::from_token(token);
                        Part::Path
                    }
                    Part::Path => {
                        self.route = BlobRoute::from_token(token);
                        Part::Version
                    }
                    Part::Version | Part::Invalid => Part::Invalid,
                };
                self.len = 0;
            } else if let Some(slot) = self.token.get_mut(self.len) {
                *slot = byte;
                self.len += 1;
            } else {
                self.len = MAX_TOKEN_BYTES + 1;
            }
        }
    }

    pub(super) fn finish(self) -> super::Result<(BlobMethod, BlobRoute)> {
        if !matches!(self.part, Part::Version) || self.token.get(..self.len) != Some(b"HTTP/1.1") {
            return Err(400);
        }
        Ok((self.method, self.route))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_across_splits_without_requiring_unknown_tokens_to_fit() {
        let cid = "ab".repeat(32);
        let cases = [
            (
                format!("GET /v1/blobs/{cid} HTTP/1.1"),
                Ok((BlobMethod::Get, BlobRoute::Read([0xab; 32]))),
            ),
            (
                format!("POST {UPLOAD_PATH} HTTP/1.1"),
                Ok((BlobMethod::Post, BlobRoute::Upload)),
            ),
            (
                format!("OPTIONS {PRESIGN_PATH} HTTP/1.1"),
                Ok((BlobMethod::Options, BlobRoute::Presign)),
            ),
            (
                format!("{} {UPLOAD_PATH} HTTP/1.1", "X".repeat(150)),
                Ok((BlobMethod::Other, BlobRoute::Upload)),
            ),
            (
                format!("GET /v1/blobs/{} HTTP/1.1", cid.to_uppercase()),
                Ok((BlobMethod::Get, BlobRoute::Other)),
            ),
            (format!("GET /v1/blobs/{cid}  HTTP/1.1"), Err(400)),
            (format!("POST {PRESIGN_PATH} HTTP/1.1 "), Err(400)),
        ];
        for (line, expected) in cases {
            for split in 0..=line.len() {
                let mut request = RequestLine::new();
                let (prefix, suffix) = line.as_bytes().split_at(split);
                request.feed(prefix);
                request.feed(suffix);
                assert_eq!(request.finish(), expected);
            }
        }
    }
}
