const SENSITIVE_FIELD_NAMES: &[&str] = &[
    "release_token",
    "approval_code",
    "private_key",
    "secret",
    "secret_key",
    "password",
    "smtp_password",
    "otp",
    "otp_code",
    "seed",
    "session_key",
    "auth_token",
    "access_token",
    "bearer_token",
    "api_key",
    "authorization",
    "cookie",
    "set_cookie",
    "set-cookie",
];

const SENSITIVE_QUERY_KEYS: &[&str] = &[
    "token",
    "access_token",
    "auth",
    "auth_token",
    "approval_code",
    "release_token",
    "otp",
    "key",
    "api_key",
    "secret",
    "password",
];

const ENV_SENSITIVE_SUFFIXES: &[&str] = &[
    "KEY", "TOKEN", "SECRET", "PASSWORD", "CODE", "SEED", "NONCE",
];

pub(super) fn redact_log_bytes(raw: &[u8]) -> Vec<u8> {
    if raw.is_empty() {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(raw);
    let mut out = String::with_capacity(text.len());
    for segment in text.split_inclusive('\n') {
        let (line, suffix) = if let Some(stripped) = segment.strip_suffix("\r\n") {
            (stripped, "\r\n")
        } else if let Some(stripped) = segment.strip_suffix('\n') {
            (stripped, "\n")
        } else {
            (segment, "")
        };
        out.push_str(&redact_log_line(line));
        out.push_str(suffix);
    }
    out.into_bytes()
}

pub(super) fn redact_log_line(line: &str) -> String {
    let s = redact_http_headers(line);
    let s = redact_oasis7_env_assignments(&s);
    let s = redact_json_string_fields(&s);
    let s = redact_kv_fields(&s);
    redact_query_params(&s)
}

fn redact_http_headers(input: &str) -> String {
    let mut current = input.to_string();
    for header in ["authorization", "cookie", "set-cookie"] {
        current = replace_header_value(&current, header);
    }
    current
}

fn replace_header_value(line: &str, header_lower: &str) -> String {
    let lower = line.to_ascii_lowercase();
    let needle = format!("{header_lower}:");
    let mut out = String::with_capacity(line.len());
    let mut cursor = 0usize;
    while let Some(rel) = lower[cursor..].find(&needle) {
        let match_start = cursor + rel;
        let prev_ok = match_start == 0
            || (!line.as_bytes()[match_start - 1].is_ascii_alphanumeric()
                && line.as_bytes()[match_start - 1] != b'_');
        let after_colon = match_start + needle.len();
        if !prev_ok {
            out.push_str(&line[cursor..after_colon]);
            cursor = after_colon;
            continue;
        }
        out.push_str(&line[cursor..after_colon]);
        out.push_str(" [REDACTED]");
        let rest = &line[after_colon..];
        let trimmed_ws = rest.len() - rest.trim_start_matches([' ', '\t']).len();
        let val_slice = &rest[trimmed_ws..];
        let end_rel = if val_slice.starts_with('"')
            || val_slice.starts_with('\'')
            || val_slice.starts_with("\\\"")
        {
            find_token_value_end(val_slice)
        } else {
            let raw_end = val_slice.find(['"', '\r', '\n']).unwrap_or(val_slice.len());
            if raw_end > 0
                && val_slice.as_bytes().get(raw_end) == Some(&b'"')
                && val_slice.as_bytes()[raw_end - 1] == b'\\'
            {
                raw_end - 1
            } else {
                raw_end
            }
        };
        cursor = after_colon + trimmed_ws + end_rel;
    }
    out.push_str(&line[cursor..]);
    out
}

fn redact_oasis7_env_assignments(line: &str) -> String {
    let bytes = line.as_bytes();
    let mut out = String::with_capacity(line.len());
    let mut cursor = 0usize;
    while let Some(rel) = line[cursor..].find("OASIS7_") {
        let start = cursor + rel;
        let mut end_name = start + "OASIS7_".len();
        while end_name < bytes.len()
            && (bytes[end_name].is_ascii_uppercase()
                || bytes[end_name].is_ascii_digit()
                || bytes[end_name] == b'_')
        {
            end_name += 1;
        }
        let var_name = &line[start..end_name];
        let is_sensitive = ENV_SENSITIVE_SUFFIXES
            .iter()
            .any(|suffix| var_name.ends_with(suffix));
        if is_sensitive && end_name < bytes.len() && bytes[end_name] == b'=' {
            out.push_str(&line[cursor..=end_name]);
            out.push_str("[REDACTED]");
            let val_start = end_name + 1;
            let val_end = find_token_value_end(&line[val_start..]);
            cursor = val_start + val_end;
        } else {
            out.push_str(&line[cursor..end_name]);
            cursor = end_name;
        }
    }
    out.push_str(&line[cursor..]);
    out
}

fn redact_json_string_fields(line: &str) -> String {
    let mut current = line.to_string();
    for &field in SENSITIVE_FIELD_NAMES {
        current = redact_single_json_field(&current, field);
        current = redact_single_escaped_json_field(&current, field);
    }
    current
}

fn redact_single_json_field(line: &str, field_lower: &str) -> String {
    let lower = line.to_ascii_lowercase();
    let quoted = format!("\"{field_lower}\"");
    let mut out = String::with_capacity(line.len());
    let mut cursor = 0usize;
    while let Some(rel) = lower[cursor..].find(&quoted) {
        let key_start = cursor + rel;
        if key_start > 0 && line.as_bytes()[key_start - 1] == b'\\' {
            out.push_str(&line[cursor..key_start + quoted.len()]);
            cursor = key_start + quoted.len();
            continue;
        }
        let after_key = key_start + quoted.len();
        let rest = &line[after_key..];
        let ws1 = rest.len() - rest.trim_start_matches([' ', '\t']).len();
        if !rest[ws1..].starts_with(':') {
            out.push_str(&line[cursor..after_key]);
            cursor = after_key;
            continue;
        }
        let after_colon = after_key + ws1 + 1;
        let rest2 = &line[after_colon..];
        let ws2 = rest2.len() - rest2.trim_start_matches([' ', '\t']).len();
        if !rest2[ws2..].starts_with('"') {
            out.push_str(&line[cursor..after_colon]);
            cursor = after_colon;
            continue;
        }
        let val_quote_open = after_colon + ws2;
        let val_body = &line[val_quote_open + 1..];
        if let Some(close_rel) = find_unescaped_quote(val_body, b'"') {
            out.push_str(&line[cursor..=val_quote_open]);
            out.push_str("[REDACTED]\"");
            cursor = val_quote_open + 1 + close_rel + 1;
        } else {
            out.push_str(&line[cursor..=val_quote_open]);
            out.push_str("[REDACTED]");
            cursor = line.len();
        }
    }
    out.push_str(&line[cursor..]);
    out
}

fn redact_single_escaped_json_field(line: &str, field_lower: &str) -> String {
    let lower = line.to_ascii_lowercase();
    let escaped_quoted = format!("\\\"{field_lower}\\\"");
    let mut out = String::with_capacity(line.len());
    let mut cursor = 0usize;
    while let Some(rel) = lower[cursor..].find(&escaped_quoted) {
        let key_start = cursor + rel;
        let after_key = key_start + escaped_quoted.len();
        let rest = &line[after_key..];
        let ws1 = rest.len() - rest.trim_start_matches([' ', '\t']).len();
        if !rest[ws1..].starts_with(':') {
            out.push_str(&line[cursor..after_key]);
            cursor = after_key;
            continue;
        }
        let after_colon = after_key + ws1 + 1;
        let rest2 = &line[after_colon..];
        let ws2 = rest2.len() - rest2.trim_start_matches([' ', '\t']).len();
        if !rest2[ws2..].starts_with("\\\"") {
            out.push_str(&line[cursor..after_colon]);
            cursor = after_colon;
            continue;
        }
        let val_open_end = after_colon + ws2 + 2;
        let val_body = &line[val_open_end..];
        out.push_str(&line[cursor..val_open_end]);
        out.push_str("[REDACTED]");
        cursor = val_open_end + find_escaped_quote_body_end(val_body, true);
    }
    out.push_str(&line[cursor..]);
    out
}

fn redact_kv_fields(line: &str) -> String {
    let mut current = line.to_string();
    for &field in SENSITIVE_FIELD_NAMES {
        current = redact_single_kv_field(&current, field);
    }
    current
}

fn redact_single_kv_field(line: &str, field_lower: &str) -> String {
    let lower = line.to_ascii_lowercase();
    let mut out = String::with_capacity(line.len());
    let mut cursor = 0usize;
    while let Some(rel) = lower[cursor..].find(field_lower) {
        let start = cursor + rel;
        let end_key = start + field_lower.len();
        let prev_byte = (start > 0).then(|| line.as_bytes()[start - 1]);
        // Skip JSON `"key"` / `\"key\"` matches already handled above and substrings inside longer identifiers.
        let boundary_ok = match prev_byte {
            None => true,
            Some(b'"') => false,
            Some(b) => !b.is_ascii_alphanumeric() && b != b'_' && b != b'-',
        };
        if !boundary_ok {
            out.push_str(&line[cursor..end_key]);
            cursor = end_key;
            continue;
        }
        let rest = &line[end_key..];
        let ws = rest.len() - rest.trim_start_matches([' ', '\t']).len();
        let sep_pos = end_key + ws;
        if sep_pos >= line.len() || !matches!(line.as_bytes()[sep_pos], b'=' | b':') {
            out.push_str(&line[cursor..end_key]);
            cursor = end_key;
            continue;
        }
        let sep = line.as_bytes()[sep_pos] as char;
        let after_sep = sep_pos + 1;
        let rest_val = &line[after_sep..];
        let ws_val = rest_val.len() - rest_val.trim_start_matches([' ', '\t']).len();
        let val_start = after_sep + ws_val;
        if line[val_start..].starts_with("[REDACTED]") {
            out.push_str(&line[cursor..val_start + "[REDACTED]".len()]);
            cursor = val_start + "[REDACTED]".len();
            continue;
        }
        out.push_str(&line[cursor..end_key]);
        out.push(sep);
        out.push_str("[REDACTED]");
        let val_len = find_token_value_end(&line[val_start..]);
        cursor = val_start + val_len;
    }
    out.push_str(&line[cursor..]);
    out
}

fn redact_query_params(line: &str) -> String {
    let lower = line.to_ascii_lowercase();
    let mut out = String::with_capacity(line.len());
    let mut cursor = 0usize;
    let bytes = line.as_bytes();
    while cursor < bytes.len() {
        let Some(rel) = line[cursor..].find(['?', '&']) else {
            break;
        };
        let sep_idx = cursor + rel;
        let key_start = sep_idx + 1;
        let Some(eq_rel) = line[key_start..].find('=') else {
            out.push_str(&line[cursor..key_start]);
            cursor = key_start;
            continue;
        };
        let eq_idx = key_start + eq_rel;
        let key_lower = &lower[key_start..eq_idx];
        if !key_lower.is_empty()
            && key_lower
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
            && SENSITIVE_QUERY_KEYS.contains(&key_lower)
        {
            out.push_str(&line[cursor..=eq_idx]);
            out.push_str("[REDACTED]");
            let val_start = eq_idx + 1;
            let val_end = line[val_start..]
                .find(['&', ' ', '\t', '"', '\'', '\\', '#', '\r', '\n'])
                .unwrap_or(line.len() - val_start);
            cursor = val_start + val_end;
        } else {
            out.push_str(&line[cursor..key_start]);
            cursor = key_start;
        }
    }
    out.push_str(&line[cursor..]);
    out
}

fn find_unescaped_quote(body: &str, quote_byte: u8) -> Option<usize> {
    let bytes = body.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i += 2;
            continue;
        }
        if bytes[i] == quote_byte {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn find_escaped_quote_body_end(val_body: &str, keep_closing_escaped_quote: bool) -> usize {
    let bytes = val_body.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        if b == b'\r' || b == b'\n' {
            return i;
        }
        if b == b'"' {
            let bs = bytes[..i].iter().rev().take_while(|&&c| c == b'\\').count();
            if bs % 2 == 0 {
                return i;
            }
            if bs == 1 {
                return if keep_closing_escaped_quote {
                    i - 1
                } else {
                    i + 1
                };
            }
        }
    }
    val_body.len()
}

fn find_token_value_end(slice: &str) -> usize {
    if let Some(stripped) = slice.strip_prefix("\\\"") {
        return 2 + find_escaped_quote_body_end(stripped, false);
    }
    if let Some(stripped) = slice.strip_prefix('"') {
        if let Some(end_q) = find_unescaped_quote(stripped, b'"') {
            return end_q + 2;
        }
        return slice.find(['\r', '\n']).unwrap_or(slice.len());
    }
    if let Some(stripped) = slice.strip_prefix('\'') {
        if let Some(end_q) = find_unescaped_quote(stripped, b'\'') {
            return end_q + 2;
        }
        return slice.find(['\r', '\n']).unwrap_or(slice.len());
    }
    slice
        .find([
            ' ', '\t', ',', ';', '&', '"', '\'', '\\', '}', ')', ']', '\r', '\n',
        ])
        .unwrap_or(slice.len())
}

// --- Pure-Rust POSIX USTAR + RFC 1952 Gzip (RFC 1951 Fixed-Huffman LZ77) Archiver ---

pub(super) struct UstarBuilder {
    tar_bytes: Vec<u8>,
    mtime_secs: u64,
}

impl UstarBuilder {
    pub(super) fn new(mtime_secs: u64) -> Self {
        Self {
            tar_bytes: Vec::new(),
            mtime_secs,
        }
    }

    pub(super) fn add_regular_file(
        &mut self,
        relative_path: &str,
        data: &[u8],
    ) -> Result<(), String> {
        if relative_path.is_empty()
            || relative_path.starts_with('/')
            || relative_path.contains("..")
            || relative_path.len() > 100
        {
            return Err(format!("invalid tar member path `{relative_path}`"));
        }
        let mut header = [0u8; 512];
        header[..relative_path.len()].copy_from_slice(relative_path.as_bytes());
        write_octal_field(&mut header[100..108], 0o640, 7);
        write_octal_field(&mut header[108..116], 0, 7);
        write_octal_field(&mut header[116..124], 0, 7);
        write_octal_field(&mut header[124..136], data.len() as u64, 11);
        write_octal_field(&mut header[136..148], self.mtime_secs, 11);
        header[148..156].fill(b' ');
        header[156] = b'0'; // regular file
        header[257..263].copy_from_slice(b"ustar\0");
        header[263..265].copy_from_slice(b"00");

        let checksum: u64 = header.iter().map(|&b| u64::from(b)).sum();
        let chk_str = format!("{checksum:06o}\0 ");
        header[148..156].copy_from_slice(chk_str.as_bytes());

        self.tar_bytes.extend_from_slice(&header);
        self.tar_bytes.extend_from_slice(data);
        let rem = data.len() % 512;
        if rem != 0 {
            let pad = 512 - rem;
            self.tar_bytes.resize(self.tar_bytes.len() + pad, 0);
        }
        Ok(())
    }

    pub(super) fn finish_gzip(mut self) -> Vec<u8> {
        // Two 512-byte zero blocks terminate a POSIX tar archive.
        self.tar_bytes.resize(self.tar_bytes.len() + 1024, 0);
        gzip_compress(&self.tar_bytes, self.mtime_secs as u32)
    }
}

fn write_octal_field(slot: &mut [u8], value: u64, digits: usize) {
    let formatted = format!("{value:0width$o}", width = digits);
    let bytes = formatted.as_bytes();
    let copy_len = bytes.len().min(digits);
    slot[..copy_len].copy_from_slice(&bytes[bytes.len() - copy_len..]);
    if copy_len < slot.len() {
        slot[copy_len] = 0;
    }
}

pub(super) fn gzip_compress(input: &[u8], mtime: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity((input.len() / 2).max(64));
    // RFC 1952 10-byte header: ID1=0x1f, ID2=0x8b, CM=8 (deflate), FLG=0, MTIME, XFL=0, OS=3 (Unix)
    out.extend_from_slice(&[0x1f, 0x8b, 0x08, 0x00]);
    out.extend_from_slice(&mtime.to_le_bytes());
    out.extend_from_slice(&[0x00, 0x03]);

    deflate_fixed_lz77(input, &mut out);

    let crc = crc32_ieee(input);
    out.extend_from_slice(&crc.to_le_bytes());
    out.extend_from_slice(&(input.len() as u32).to_le_bytes());
    out
}

fn crc32_ieee(data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xedb8_8320 & mask);
        }
    }
    !crc
}

struct BitWriter<'a> {
    out: &'a mut Vec<u8>,
    bit_buf: u32,
    bit_count: u8,
}

impl<'a> BitWriter<'a> {
    fn new(out: &'a mut Vec<u8>) -> Self {
        Self {
            out,
            bit_buf: 0,
            bit_count: 0,
        }
    }

    fn write_bits_lsb(&mut self, value: u32, count: u8) {
        self.bit_buf |= (value & ((1u32 << count) - 1)) << self.bit_count;
        self.bit_count += count;
        while self.bit_count >= 8 {
            self.out.push((self.bit_buf & 0xff) as u8);
            self.bit_buf >>= 8;
            self.bit_count -= 8;
        }
    }

    fn write_huffman_msb(&mut self, code: u32, len: u8) {
        for shift in (0..len).rev() {
            let bit = (code >> shift) & 1;
            self.write_bits_lsb(bit, 1);
        }
    }

    fn write_fixed_lit_or_len(&mut self, sym: u16) {
        match sym {
            0..=143 => self.write_huffman_msb(u32::from(sym) + 48, 8),
            144..=255 => self.write_huffman_msb(u32::from(sym - 144) + 400, 9),
            256..=279 => self.write_huffman_msb(u32::from(sym - 256), 7),
            280..=287 => self.write_huffman_msb(u32::from(sym - 280) + 192, 8),
            _ => unreachable!(),
        }
    }

    fn finish(self) {
        if self.bit_count > 0 {
            self.out.push((self.bit_buf & 0xff) as u8);
        }
    }
}

fn deflate_fixed_lz77(input: &[u8], out: &mut Vec<u8>) {
    let mut bw = BitWriter::new(out);
    // Single final fixed-Huffman block: BFINAL = 1, BTYPE = 01 (value 1 in 2 LSB-first bits).
    bw.write_bits_lsb(1, 1);
    bw.write_bits_lsb(0b01, 2);

    const HASH_BITS: usize = 13;
    const HASH_SIZE: usize = 1 << HASH_BITS;
    const MAX_DIST: usize = 32_768;
    const MAX_LEN: usize = 258;
    const MAX_CHAIN: usize = 16;

    let mut head = vec![usize::MAX; HASH_SIZE];
    let mut prev = vec![usize::MAX; MAX_DIST];
    let n = input.len();
    let mut pos = 0usize;

    let hash3 = |slice: &[u8]| -> usize {
        let v = (u32::from(slice[0]) << 16) ^ (u32::from(slice[1]) << 8) ^ u32::from(slice[2]);
        (v.wrapping_mul(0x9e37_79b1) >> (32 - HASH_BITS)) as usize
    };

    while pos < n {
        let mut best_len = 0usize;
        let mut best_dist = 0usize;

        if pos + 3 <= n {
            let h = hash3(&input[pos..pos + 3]);
            let mut cand = head[h];
            prev[pos & (MAX_DIST - 1)] = cand;
            head[h] = pos;

            let max_match = (n - pos).min(MAX_LEN);
            let mut steps = 0usize;
            while cand != usize::MAX && pos - cand <= MAX_DIST && steps < MAX_CHAIN {
                if input[cand + best_len] == input[pos + best_len]
                    && input[cand..cand + 3] == input[pos..pos + 3]
                {
                    let mut mlen = 3usize;
                    while mlen < max_match && input[cand + mlen] == input[pos + mlen] {
                        mlen += 1;
                    }
                    if mlen > best_len {
                        best_len = mlen;
                        best_dist = pos - cand;
                        if best_len == max_match {
                            break;
                        }
                    }
                }
                let next_cand = prev[cand & (MAX_DIST - 1)];
                if next_cand >= cand {
                    break;
                }
                cand = next_cand;
                steps += 1;
            }
        }

        if best_len >= 3 {
            let (l_sym, l_extra_bits, l_extra_val) = encode_length(best_len);
            bw.write_fixed_lit_or_len(l_sym);
            if l_extra_bits > 0 {
                bw.write_bits_lsb(l_extra_val, l_extra_bits);
            }
            let (d_sym, d_extra_bits, d_extra_val) = encode_distance(best_dist);
            bw.write_huffman_msb(u32::from(d_sym), 5);
            if d_extra_bits > 0 {
                bw.write_bits_lsb(d_extra_val, d_extra_bits);
            }
            // Insert intermediate positions into hash chains for better compression on logs.
            let step_end = (pos + best_len).min(n.saturating_sub(2));
            for p in (pos + 1)..step_end {
                let h = hash3(&input[p..p + 3]);
                prev[p & (MAX_DIST - 1)] = head[h];
                head[h] = p;
            }
            pos += best_len;
        } else {
            bw.write_fixed_lit_or_len(u16::from(input[pos]));
            pos += 1;
        }
    }

    // End-of-block symbol 256
    bw.write_fixed_lit_or_len(256);
    bw.finish();
}

fn encode_length(len: usize) -> (u16, u8, u32) {
    debug_assert!((3..=258).contains(&len));
    if len == 258 {
        return (285, 0, 0);
    }
    if len <= 10 {
        return ((257 + (len - 3)) as u16, 0, 0);
    }
    let mut code = 265u16;
    for extra in 1..=5u8 {
        let step = 1usize << extra;
        for group in 0..4usize {
            let base = 3 + ((4 + group) << extra);
            if len < base + step {
                return (code, extra, (len - base) as u32);
            }
            code += 1;
        }
    }
    unreachable!()
}

fn encode_distance(dist: usize) -> (u8, u8, u32) {
    debug_assert!((1..=32_768).contains(&dist));
    if dist <= 4 {
        return ((dist - 1) as u8, 0, 0);
    }
    let mut code = 4u8;
    for extra in 1..=13u8 {
        let step = 1usize << extra;
        for group in 0..2usize {
            let base = 1 + ((2 + group) << extra);
            if dist < base + step {
                return (code, extra, (dist - base) as u32);
            }
            code += 1;
        }
    }
    unreachable!()
}
