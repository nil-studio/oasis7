//! Pure-`std` FIPS 180-4 SHA-256 and JSON string escaping utilities.

use std::fmt::Write as _;

const HEX_LOWER: &[u8; 16] = b"0123456789abcdef";

const K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

const INITIAL_STATE: [u32; 8] = [
    0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
];

#[derive(Clone)]
pub struct Sha256 {
    state: [u32; 8],
    buffer: [u8; 64],
    buffer_len: usize,
    total_bits: u64,
}

impl Default for Sha256 {
    fn default() -> Self {
        Self::new()
    }
}

impl Sha256 {
    #[must_use]
    pub fn new() -> Self {
        Self {
            state: INITIAL_STATE,
            buffer: [0u8; 64],
            buffer_len: 0,
            total_bits: 0,
        }
    }

    pub fn update(&mut self, mut data: &[u8]) {
        self.total_bits = self
            .total_bits
            .wrapping_add((data.len() as u64).wrapping_mul(8));

        if self.buffer_len > 0 {
            let needed = 64 - self.buffer_len;
            if data.len() < needed {
                self.buffer[self.buffer_len..self.buffer_len + data.len()].copy_from_slice(data);
                self.buffer_len += data.len();
                return;
            }
            self.buffer[self.buffer_len..64].copy_from_slice(&data[..needed]);
            let block = self.buffer;
            self.compress_blocks(std::slice::from_ref(&block));
            self.buffer_len = 0;
            data = &data[needed..];
        }

        let (chunks, rem) = data.as_chunks::<64>();
        if !chunks.is_empty() {
            self.compress_blocks(chunks);
        }

        if !rem.is_empty() {
            self.buffer[..rem.len()].copy_from_slice(rem);
            self.buffer_len = rem.len();
        }
    }

    #[must_use]
    pub fn finalize(mut self) -> [u8; 32] {
        self.buffer[self.buffer_len] = 0x80;
        self.buffer_len += 1;

        if self.buffer_len > 56 {
            self.buffer[self.buffer_len..64].fill(0);
            let block = self.buffer;
            self.compress_blocks(std::slice::from_ref(&block));
            self.buffer_len = 0;
        }

        self.buffer[self.buffer_len..56].fill(0);
        self.buffer[56..64].copy_from_slice(&self.total_bits.to_be_bytes());
        let final_block = self.buffer;
        self.compress_blocks(std::slice::from_ref(&final_block));

        let mut out = [0u8; 32];
        let mut idx = 0;
        while idx < 8 {
            out[idx * 4..(idx + 1) * 4].copy_from_slice(&self.state[idx].to_be_bytes());
            idx += 1;
        }
        out
    }

    fn compress_blocks(&mut self, blocks: &[[u8; 64]]) {
        #[cfg(target_arch = "x86_64")]
        if std::is_x86_feature_detected!("sha")
            && std::is_x86_feature_detected!("sse4.1")
            && std::is_x86_feature_detected!("ssse3")
        {
            // SAFETY: Runtime CPUID check above guarantees SHA-NI, SSE4.1, and SSSE3 support.
            unsafe {
                self.compress_blocks_sha_ni(blocks);
            }
            return;
        }
        for block in blocks {
            self.compress_block_scalar(block);
        }
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "sha,sse4.1,ssse3")]
    unsafe fn compress_blocks_sha_ni(&mut self, blocks: &[[u8; 64]]) {
        use std::arch::x86_64::{
            __m128i, _mm_add_epi32, _mm_alignr_epi8, _mm_loadu_si128, _mm_set_epi8, _mm_set_epi32,
            _mm_sha256msg1_epu32, _mm_sha256msg2_epu32, _mm_sha256rnds2_epu32, _mm_shuffle_epi8,
            _mm_shuffle_epi32, _mm_storeu_si128,
        };

        let shuf_mask = _mm_set_epi8(12, 13, 14, 15, 8, 9, 10, 11, 4, 5, 6, 7, 0, 1, 2, 3);
        let mut abef = _mm_set_epi32(
            self.state[0] as i32,
            self.state[1] as i32,
            self.state[4] as i32,
            self.state[5] as i32,
        );
        let mut cdgh = _mm_set_epi32(
            self.state[2] as i32,
            self.state[3] as i32,
            self.state[6] as i32,
            self.state[7] as i32,
        );

        macro_rules! k4 {
            ($i:expr) => {
                _mm_set_epi32(
                    K[$i + 3] as i32,
                    K[$i + 2] as i32,
                    K[$i + 1] as i32,
                    K[$i] as i32,
                )
            };
        }

        macro_rules! rounds4 {
            ($abef:ident, $cdgh:ident, $msg:ident, $i:expr) => {
                let mut msg_k = _mm_add_epi32($msg, k4!($i));
                $cdgh = _mm_sha256rnds2_epu32($cdgh, $abef, msg_k);
                msg_k = _mm_shuffle_epi32(msg_k, 0x0E);
                $abef = _mm_sha256rnds2_epu32($abef, $cdgh, msg_k);
            };
        }

        macro_rules! schedule {
            ($m0:ident, $m1:ident, $m2:ident, $m3:ident) => {
                $m0 = _mm_sha256msg1_epu32($m0, $m1);
                $m0 = _mm_add_epi32($m0, _mm_alignr_epi8($m3, $m2, 4));
                $m0 = _mm_sha256msg2_epu32($m0, $m3);
            };
        }

        for block in blocks {
            let abef_save = abef;
            let cdgh_save = cdgh;

            let ptr = block.as_ptr().cast::<__m128i>();
            // SAFETY: `block` is 64 bytes, covering four unaligned 16-byte loads.
            let mut msg0 = _mm_shuffle_epi8(unsafe { _mm_loadu_si128(ptr) }, shuf_mask);
            let mut msg1 = _mm_shuffle_epi8(unsafe { _mm_loadu_si128(ptr.add(1)) }, shuf_mask);
            let mut msg2 = _mm_shuffle_epi8(unsafe { _mm_loadu_si128(ptr.add(2)) }, shuf_mask);
            let mut msg3 = _mm_shuffle_epi8(unsafe { _mm_loadu_si128(ptr.add(3)) }, shuf_mask);

            rounds4!(abef, cdgh, msg0, 0);
            rounds4!(abef, cdgh, msg1, 4);
            rounds4!(abef, cdgh, msg2, 8);
            rounds4!(abef, cdgh, msg3, 12);

            schedule!(msg0, msg1, msg2, msg3);
            rounds4!(abef, cdgh, msg0, 16);
            schedule!(msg1, msg2, msg3, msg0);
            rounds4!(abef, cdgh, msg1, 20);
            schedule!(msg2, msg3, msg0, msg1);
            rounds4!(abef, cdgh, msg2, 24);
            schedule!(msg3, msg0, msg1, msg2);
            rounds4!(abef, cdgh, msg3, 28);

            schedule!(msg0, msg1, msg2, msg3);
            rounds4!(abef, cdgh, msg0, 32);
            schedule!(msg1, msg2, msg3, msg0);
            rounds4!(abef, cdgh, msg1, 36);
            schedule!(msg2, msg3, msg0, msg1);
            rounds4!(abef, cdgh, msg2, 40);
            schedule!(msg3, msg0, msg1, msg2);
            rounds4!(abef, cdgh, msg3, 44);

            schedule!(msg0, msg1, msg2, msg3);
            rounds4!(abef, cdgh, msg0, 48);
            schedule!(msg1, msg2, msg3, msg0);
            rounds4!(abef, cdgh, msg1, 52);
            schedule!(msg2, msg3, msg0, msg1);
            rounds4!(abef, cdgh, msg2, 56);
            schedule!(msg3, msg0, msg1, msg2);
            rounds4!(abef, cdgh, msg3, 60);

            abef = _mm_add_epi32(abef, abef_save);
            cdgh = _mm_add_epi32(cdgh, cdgh_save);
        }

        let mut abef_out = [0i32; 4];
        let mut cdgh_out = [0i32; 4];
        // SAFETY: Both arrays are 16 bytes for unaligned 128-bit stores.
        unsafe {
            _mm_storeu_si128(abef_out.as_mut_ptr().cast::<__m128i>(), abef);
            _mm_storeu_si128(cdgh_out.as_mut_ptr().cast::<__m128i>(), cdgh);
        }
        self.state[0] = abef_out[3] as u32;
        self.state[1] = abef_out[2] as u32;
        self.state[2] = cdgh_out[3] as u32;
        self.state[3] = cdgh_out[2] as u32;
        self.state[4] = abef_out[1] as u32;
        self.state[5] = abef_out[0] as u32;
        self.state[6] = cdgh_out[1] as u32;
        self.state[7] = cdgh_out[0] as u32;
    }

    fn compress_block_scalar(&mut self, block: &[u8; 64]) {
        let mut w = [0u32; 64];
        w[0] = u32::from_be_bytes([block[0], block[1], block[2], block[3]]);
        w[1] = u32::from_be_bytes([block[4], block[5], block[6], block[7]]);
        w[2] = u32::from_be_bytes([block[8], block[9], block[10], block[11]]);
        w[3] = u32::from_be_bytes([block[12], block[13], block[14], block[15]]);
        w[4] = u32::from_be_bytes([block[16], block[17], block[18], block[19]]);
        w[5] = u32::from_be_bytes([block[20], block[21], block[22], block[23]]);
        w[6] = u32::from_be_bytes([block[24], block[25], block[26], block[27]]);
        w[7] = u32::from_be_bytes([block[28], block[29], block[30], block[31]]);
        w[8] = u32::from_be_bytes([block[32], block[33], block[34], block[35]]);
        w[9] = u32::from_be_bytes([block[36], block[37], block[38], block[39]]);
        w[10] = u32::from_be_bytes([block[40], block[41], block[42], block[43]]);
        w[11] = u32::from_be_bytes([block[44], block[45], block[46], block[47]]);
        w[12] = u32::from_be_bytes([block[48], block[49], block[50], block[51]]);
        w[13] = u32::from_be_bytes([block[52], block[53], block[54], block[55]]);
        w[14] = u32::from_be_bytes([block[56], block[57], block[58], block[59]]);
        w[15] = u32::from_be_bytes([block[60], block[61], block[62], block[63]]);

        let mut i = 16;
        while i < 64 {
            let w15 = w[i - 15];
            let w2 = w[i - 2];
            let s0 = w15.rotate_right(7) ^ w15.rotate_right(18) ^ (w15 >> 3);
            let s1 = w2.rotate_right(17) ^ w2.rotate_right(19) ^ (w2 >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
            i += 1;
        }

        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = self.state;
        let mut r = 0;
        while r < 64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[r])
                .wrapping_add(w[r]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
            r += 1;
        }

        self.state[0] = self.state[0].wrapping_add(a);
        self.state[1] = self.state[1].wrapping_add(b);
        self.state[2] = self.state[2].wrapping_add(c);
        self.state[3] = self.state[3].wrapping_add(d);
        self.state[4] = self.state[4].wrapping_add(e);
        self.state[5] = self.state[5].wrapping_add(f);
        self.state[6] = self.state[6].wrapping_add(g);
        self.state[7] = self.state[7].wrapping_add(h);
    }
}

#[must_use]
pub fn digest_to_hex(digest: &[u8; 32]) -> String {
    let mut out = [0u8; 64];
    let mut i = 0;
    while i < 32 {
        let byte = digest[i];
        out[i * 2] = HEX_LOWER[(byte >> 4) as usize];
        out[i * 2 + 1] = HEX_LOWER[(byte & 0x0f) as usize];
        i += 1;
    }
    std::str::from_utf8(&out)
        .expect("hex digits are ASCII")
        .to_owned()
}

#[must_use]
pub fn sha256_hex(data: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(data);
    digest_to_hex(&hasher.finalize())
}

/// Fast SHA-256 for large regular files (`>= 1 MiB`) on Unix by piping the already-opened
/// file descriptor into `sha256sum` stdin (zero path arguments / zero TOCTOU race).
/// Returns `None` when the file is small, non-Unix, or `sha256sum` is unavailable so callers
/// fall back to in-process `Sha256`.
#[must_use]
pub fn sha256_regular_file_fast(
    path: &std::path::Path,
    expected_len: Option<u64>,
) -> Option<String> {
    #[cfg(not(unix))]
    {
        let _ = (path, expected_len);
        return None;
    }
    #[cfg(unix)]
    {
        use std::fs::{self, File};
        use std::process::{Command, Stdio};

        const MIN_FAST_BYTES: u64 = 1 << 20;
        let file = File::open(path).ok()?;
        let meta = file.metadata().ok()?;
        if !meta.is_file() || meta.len() < MIN_FAST_BYTES {
            return None;
        }
        if let Some(exp) = expected_len
            && meta.len() != exp
        {
            return None;
        }
        let out = Command::new("sha256sum")
            .stdin(Stdio::from(file))
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .output()
            .ok()?;
        if !out.status.success() || out.stdout.len() < 64 {
            return None;
        }
        let digest = std::str::from_utf8(&out.stdout[..64]).ok()?;
        if !digest
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return None;
        }
        let rest = std::str::from_utf8(&out.stdout[64..]).ok()?;
        if rest != "  -\n" && rest != " *-\n" {
            return None;
        }
        if let Some(exp) = expected_len {
            let post = fs::symlink_metadata(path).ok()?;
            if post.file_type().is_symlink() || !post.is_file() || post.len() != exp {
                return None;
            }
        }
        Some(digest.to_owned())
    }
}

#[must_use]
pub fn json_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 2);
    for ch in input.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\x08' => out.push_str("\\b"),
            '\x0c' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sha256_scalar_reference(data: &[u8]) -> String {
        let mut h = Sha256::new();
        h.total_bits = (data.len() as u64).wrapping_mul(8);
        let (chunks, rem) = data.as_chunks::<64>();
        for block in chunks {
            h.compress_block_scalar(block);
        }
        let mut tail = [0u8; 64];
        tail[..rem.len()].copy_from_slice(rem);
        tail[rem.len()] = 0x80;
        if rem.len() + 1 > 56 {
            h.compress_block_scalar(&tail);
            tail.fill(0);
        }
        tail[56..64].copy_from_slice(&h.total_bits.to_be_bytes());
        h.compress_block_scalar(&tail);
        let mut out = [0u8; 32];
        for (idx, word) in h.state.iter().enumerate() {
            out[idx * 4..(idx + 1) * 4].copy_from_slice(&word.to_be_bytes());
        }
        digest_to_hex(&out)
    }

    #[test]
    fn sha256_matches_nist_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
    }

    #[test]
    fn sha256_streaming_and_hw_accel_match_scalar_reference() {
        let payload: Vec<u8> = (0..131_137usize)
            .map(|i| ((i.wrapping_mul(37) ^ (i >> 3)) & 0xff) as u8)
            .collect();
        for len in [
            0usize,
            1,
            55,
            56,
            63,
            64,
            65,
            127,
            128,
            129,
            1024,
            65_537,
            payload.len(),
        ] {
            let slice = &payload[..len];
            let expected = sha256_scalar_reference(slice);
            assert_eq!(sha256_hex(slice), expected, "mismatch at len={len}");
            let mut streamed = Sha256::new();
            for chunk in slice.chunks(19) {
                streamed.update(chunk);
            }
            assert_eq!(
                digest_to_hex(&streamed.finalize()),
                expected,
                "streaming mismatch at len={len}"
            );
        }
    }

    #[test]
    fn sha256_regular_file_fast_matches_in_process_digest() {
        let data = vec![0x5au8; (1 << 20) + 17];
        let tmp =
            std::env::temp_dir().join(format!("oasis7-ci-sha256-fast-{}.bin", std::process::id()));
        std::fs::write(&tmp, &data).expect("write temp blob");
        let fast = sha256_regular_file_fast(&tmp, Some(data.len() as u64));
        let _ = std::fs::remove_file(&tmp);
        if let Some(digest) = fast {
            assert_eq!(digest, sha256_hex(&data));
        }
    }
}
