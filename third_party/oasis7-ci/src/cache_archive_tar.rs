//! Pure-std USTAR tar reader/writer and RFC 8878 single-frame zstd boundary validator.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;

pub const TAR_BLOCKSIZE: usize = 512;
pub const TAR_RECORDSIZE: usize = 10_240;
pub const ZSTD_WINDOW_BYTES: u64 = 64 * 1024 * 1024;
pub const MAX_ZSTD_BLOCKS: usize = 1_000_000;
const ZSTD_MAGIC: [u8; 4] = [0x28, 0xb5, 0x2f, 0xfd];

pub fn read_exact_or_truncated<R: Read>(reader: &mut R, buf: &mut [u8]) -> Result<(), String> {
    let mut offset = 0;
    while offset < buf.len() {
        match reader.read(&mut buf[offset..]) {
            Ok(0) => return Err("truncated workspace cache archive".to_string()),
            Ok(n) => offset += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(format!("archive read error: {e}")),
        }
    }
    Ok(())
}

pub(crate) fn write_octal_field(dst: &mut [u8], val: u64) -> Result<(), String> {
    let digits = dst.len().saturating_sub(1);
    let formatted = format!("{val:0width$o}", width = digits);
    if formatted.len() > digits {
        return Err(format!("USTAR octal field overflow for value {val}"));
    }
    dst[..digits].copy_from_slice(formatted.as_bytes());
    dst[digits] = 0;
    Ok(())
}

pub fn build_ustar_reg_header(
    name: &str,
    size: u64,
    mode: u32,
) -> Result<[u8; TAR_BLOCKSIZE], String> {
    let name_bytes = name.as_bytes();
    if name_bytes.is_empty() || name_bytes.len() > 100 || name_bytes.contains(&0) {
        return Err(format!("invalid USTAR entry name '{name}'"));
    }
    let mut block = [0u8; TAR_BLOCKSIZE];
    block[..name_bytes.len()].copy_from_slice(name_bytes);
    write_octal_field(&mut block[100..108], u64::from(mode & 0o777))?;
    write_octal_field(&mut block[108..116], 0)?;
    write_octal_field(&mut block[116..124], 0)?;
    write_octal_field(&mut block[124..136], size)?;
    write_octal_field(&mut block[136..148], 0)?;
    block[148..156].fill(b' ');
    block[156] = b'0';
    block[257..263].copy_from_slice(b"ustar\0");
    block[263..265].copy_from_slice(b"00");

    let chksum: u64 = block.iter().map(|&b| u64::from(b)).sum();
    let chk_str = format!("{chksum:06o}");
    if chk_str.len() != 6 {
        return Err("USTAR header checksum overflow".to_string());
    }
    block[148..154].copy_from_slice(chk_str.as_bytes());
    block[154] = 0;
    block[155] = b' ';
    Ok(block)
}

pub fn write_tar_padding<W: Write>(writer: &mut W, size: u64) -> Result<u64, String> {
    let rem = (size as usize) % TAR_BLOCKSIZE;
    if rem == 0 {
        return Ok(0);
    }
    let pad = TAR_BLOCKSIZE - rem;
    let zeros = [0u8; TAR_BLOCKSIZE];
    writer
        .write_all(&zeros[..pad])
        .map_err(|e| format!("failed to write tar padding: {e}"))?;
    Ok(pad as u64)
}

pub fn write_tar_record_termination<W: Write>(writer: &mut W, consumed: u64) -> Result<(), String> {
    let zero_blocks = (2 * TAR_BLOCKSIZE) as u64;
    let after_two = consumed + zero_blocks;
    let rem = (after_two as usize) % TAR_RECORDSIZE;
    let extra = if rem == 0 { 0 } else { TAR_RECORDSIZE - rem } as u64;
    let total_zeros = usize::try_from(zero_blocks + extra).unwrap_or(2 * TAR_BLOCKSIZE);
    let buf = vec![0u8; total_zeros];
    writer
        .write_all(&buf)
        .map_err(|e| format!("failed to write tar termination: {e}"))
}

pub(crate) fn parse_cstr_ascii(field: &[u8]) -> Result<&str, String> {
    let end = field.iter().position(|&b| b == 0).unwrap_or(field.len());
    if field[end..].iter().any(|&b| b != 0) {
        // USTAR allows trailing NULs; non-NUL after NUL in name/prefix is unexpected
    }
    std::str::from_utf8(&field[..end]).map_err(|_| "non-UTF8 USTAR header field".to_string())
}

pub(crate) fn parse_octal_field(field: &[u8]) -> Result<u64, String> {
    let trimmed: Vec<u8> = field
        .iter()
        .copied()
        .take_while(|&b| b != 0)
        .filter(|&b| b != b' ')
        .collect();
    if trimmed.is_empty() {
        return Ok(0);
    }
    let s = std::str::from_utf8(&trimmed)
        .map_err(|_| "invalid octal digits in USTAR header".to_string())?;
    u64::from_str_radix(s, 8).map_err(|_| format!("invalid octal field '{s}' in USTAR header"))
}

pub fn read_checked_ustar_header<R: Read>(
    reader: &mut R,
    expected_name: &str,
) -> Result<u64, String> {
    let mut block = [0u8; TAR_BLOCKSIZE];
    read_exact_or_truncated(reader, &mut block)?;

    let recorded_chksum = parse_octal_field(&block[148..156])?;
    let mut unsigned_sum: u64 = 0;
    let mut signed_sum: i64 = 0;
    for (idx, &b) in block.iter().enumerate() {
        let eff = if (148..156).contains(&idx) { b' ' } else { b };
        unsigned_sum += u64::from(eff);
        signed_sum += i64::from(eff as i8);
    }
    let matches_unsigned = recorded_chksum == unsigned_sum;
    let matches_signed = signed_sum >= 0 && recorded_chksum == (signed_sum as u64);
    if !matches_unsigned && !matches_signed {
        return Err("invalid USTAR header checksum".to_string());
    }

    let typeflag = block[156];
    if typeflag != b'0' && typeflag != 0 {
        return Err("unexpected, duplicate or unsafe workspace archive member".to_string());
    }
    let linkname = parse_cstr_ascii(&block[157..257])?;
    if !linkname.is_empty() {
        return Err("unexpected, duplicate or unsafe workspace archive member".to_string());
    }
    let raw_name = parse_cstr_ascii(&block[0..100])?;
    let prefix = if &block[257..262] == b"ustar" {
        parse_cstr_ascii(&block[345..500])?
    } else {
        ""
    };
    let full_name = if prefix.is_empty() {
        raw_name.to_string()
    } else {
        format!("{prefix}/{raw_name}")
    };
    if full_name != expected_name {
        return Err("unexpected, duplicate or unsafe workspace archive member".to_string());
    }
    parse_octal_field(&block[124..136])
}

pub fn read_checked_tar_padding<R: Read>(reader: &mut R, size: u64) -> Result<u64, String> {
    let rem = (size as usize) % TAR_BLOCKSIZE;
    if rem == 0 {
        return Ok(0);
    }
    let pad = TAR_BLOCKSIZE - rem;
    let mut buf = [0u8; TAR_BLOCKSIZE];
    read_exact_or_truncated(reader, &mut buf[..pad])?;
    if buf[..pad].iter().any(|&b| b != 0) {
        return Err("invalid workspace archive padding".to_string());
    }
    Ok(pad as u64)
}

pub fn verify_tar_record_termination<R: Read>(reader: &mut R, consumed: u64) -> Result<(), String> {
    let zero_blocks = (2 * TAR_BLOCKSIZE) as u64;
    let after_two = consumed + zero_blocks;
    let rem = (after_two as usize) % TAR_RECORDSIZE;
    let extra = if rem == 0 { 0 } else { TAR_RECORDSIZE - rem } as u64;
    let needed = usize::try_from(zero_blocks + extra).unwrap_or(2 * TAR_BLOCKSIZE);
    let mut ending = vec![0u8; needed];
    read_exact_or_truncated(reader, &mut ending)?;
    if ending.iter().any(|&b| b != 0) {
        return Err("invalid or oversized workspace archive termination".to_string());
    }
    let mut trailing = [0u8; 1];
    match reader.read(&mut trailing) {
        Ok(0) => Ok(()),
        Ok(_) => Err("invalid or oversized workspace archive termination".to_string()),
        Err(e) => Err(format!("archive trailer read error: {e}")),
    }
}

/// Validate a single bounded RFC 8878 normal zstd frame with content checksum and zero trailing bytes.
pub fn validate_zstd_single_frame(archive_path: &Path, max_expanded: u64) -> Result<(), String> {
    let mut file = File::open(archive_path)
        .map_err(|e| format!("cannot open archive '{}': {e}", archive_path.display()))?;
    let mut magic = [0u8; 4];
    read_exact_or_truncated(&mut file, &mut magic)?;
    if magic != ZSTD_MAGIC {
        return Err("compact archive must contain one normal zstd frame".to_string());
    }
    let mut desc_buf = [0u8; 1];
    read_exact_or_truncated(&mut file, &mut desc_buf)?;
    let descriptor = desc_buf[0];
    if (descriptor & 0x1b) != 0 || (descriptor & 0x04) == 0 {
        return Err("unsupported compact archive frame descriptor".to_string());
    }
    let single = (descriptor & 0x20) != 0;
    let mut window: u64 = 0;
    if !single {
        let mut win_buf = [0u8; 1];
        read_exact_or_truncated(&mut file, &mut win_buf)?;
        let value = u64::from(win_buf[0]);
        let exp = 10 + (value >> 3);
        if exp >= 63 {
            return Err("compact archive frame exceeds memory or expanded byte bounds".to_string());
        }
        let base = 1u64 << exp;
        window = base + (base >> 3) * (value & 7);
    }
    let size_bytes = match descriptor >> 6 {
        0 => usize::from(single),
        1 => 2,
        2 => 4,
        _ => 8,
    };
    let mut content_size: Option<u64> = None;
    if size_bytes > 0 {
        let mut sz_buf = [0u8; 8];
        read_exact_or_truncated(&mut file, &mut sz_buf[..size_bytes])?;
        let mut cs = u64::from_le_bytes(sz_buf);
        if size_bytes == 2 {
            cs = cs.saturating_add(256);
        }
        content_size = Some(cs);
    }
    if single {
        window = content_size.unwrap_or(0);
    }
    if window > ZSTD_WINDOW_BYTES || content_size.is_some_and(|cs| cs > max_expanded) {
        return Err("compact archive frame exceeds memory or expanded byte bounds".to_string());
    }

    let file_len = file
        .metadata()
        .map_err(|e| format!("cannot stat archive: {e}"))?
        .len();

    for _ in 0..MAX_ZSTD_BLOCKS {
        let mut blk_buf = [0u8; 3];
        read_exact_or_truncated(&mut file, &mut blk_buf)?;
        let block =
            u32::from(blk_buf[0]) | (u32::from(blk_buf[1]) << 8) | (u32::from(blk_buf[2]) << 16);
        let last_block = (block & 1) != 0;
        let kind = (block >> 1) & 3;
        let size = u64::from(block >> 3);
        if kind == 3 || size > window.min(128 * 1024) {
            return Err("invalid compact archive block header".to_string());
        }
        let skip = if kind == 1 { 1u64 } else { size };
        let cur_pos = file
            .stream_position()
            .map_err(|e| format!("seek error: {e}"))?;
        if cur_pos.saturating_add(skip) > file_len {
            return Err("truncated workspace cache archive".to_string());
        }
        file.seek(SeekFrom::Current(i64::try_from(skip).unwrap_or(0)))
            .map_err(|e| format!("seek error: {e}"))?;
        if last_block {
            let mut csum = [0u8; 4];
            read_exact_or_truncated(&mut file, &mut csum)?;
            let mut extra = [0u8; 1];
            return match file.read(&mut extra) {
                Ok(0) => Ok(()),
                Ok(_) => Err("compact archive contains trailing bytes or frames".to_string()),
                Err(e) => Err(format!("archive read error: {e}")),
            };
        }
    }
    Err("compact archive exceeds the bounded frame block count".to_string())
}

#[derive(Debug, Clone)]
pub(crate) struct UstarMemberHeader {
    pub name: String,
    pub mode: u32,
    pub size: u64,
    pub typeflag: u8,
    pub linkname: String,
}

fn split_ustar_name(path: &str) -> Result<(&str, &str), String> {
    if path.is_empty() || path.as_bytes().contains(&0) {
        return Err(format!("invalid USTAR member path '{path}'"));
    }
    if path.len() <= 100 {
        return Ok(("", path));
    }
    for (idx, b) in path.bytes().enumerate() {
        if b == b'/' {
            let (prefix, leaf) = (&path[..idx], &path[idx + 1..]);
            if !prefix.is_empty() && prefix.len() <= 155 && !leaf.is_empty() && leaf.len() <= 100 {
                return Ok((prefix, leaf));
            }
        }
    }
    Err(format!("USTAR member path exceeds length bounds: '{path}'"))
}

pub(crate) fn build_ustar_entry_header(
    name: &str,
    size: u64,
    mode: u32,
    hardlink_target: Option<&str>,
) -> Result<[u8; TAR_BLOCKSIZE], String> {
    let (prefix, leaf) = split_ustar_name(name)?;
    let mut block = [0u8; TAR_BLOCKSIZE];
    block[..leaf.len()].copy_from_slice(leaf.as_bytes());
    if !prefix.is_empty() {
        block[345..345 + prefix.len()].copy_from_slice(prefix.as_bytes());
    }
    write_octal_field(&mut block[100..108], u64::from(mode & 0o777))?;
    write_octal_field(&mut block[108..116], 0)?;
    write_octal_field(&mut block[116..124], 0)?;
    let eff_size = if hardlink_target.is_some() { 0 } else { size };
    write_octal_field(&mut block[124..136], eff_size)?;
    write_octal_field(&mut block[136..148], 0)?;
    block[148..156].fill(b' ');
    if let Some(target) = hardlink_target {
        if target.is_empty() || target.len() > 100 || target.as_bytes().contains(&0) {
            return Err(format!("invalid USTAR hardlink target '{target}'"));
        }
        block[156] = b'1';
        block[157..157 + target.len()].copy_from_slice(target.as_bytes());
    } else {
        block[156] = b'0';
    }
    block[257..263].copy_from_slice(b"ustar\0");
    block[263..265].copy_from_slice(b"00");
    let chksum: u64 = block.iter().map(|&b| u64::from(b)).sum();
    let chk = format!("{chksum:06o}");
    if chk.len() != 6 {
        return Err("USTAR header checksum overflow".to_string());
    }
    block[148..154].copy_from_slice(chk.as_bytes());
    block[154] = 0;
    block[155] = b' ';
    Ok(block)
}

pub(crate) fn read_next_ustar_member<R: Read>(
    reader: &mut R,
) -> Result<Option<UstarMemberHeader>, String> {
    let mut block = [0u8; TAR_BLOCKSIZE];
    read_exact_or_truncated(reader, &mut block)?;
    if block.iter().all(|&b| b == 0) {
        let mut second = [0u8; TAR_BLOCKSIZE];
        read_exact_or_truncated(reader, &mut second)?;
        if second.iter().any(|&b| b != 0) {
            return Err("corrupt USTAR archive EOF marker".to_string());
        }
        let mut tail = [0u8; 4096];
        let mut extra_bytes: u64 = 0;
        loop {
            match reader.read(&mut tail) {
                Ok(0) => break,
                Ok(n) => {
                    if tail[..n].iter().any(|&b| b != 0) {
                        return Err("archive contains non-zero trailing data after EOF".to_string());
                    }
                    extra_bytes = extra_bytes.saturating_add(n as u64);
                    if extra_bytes > (TAR_RECORDSIZE * 2) as u64 {
                        return Err("archive contains oversized zero trailer".to_string());
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => return Err(format!("archive trailer read error: {e}")),
            }
        }
        return Ok(None);
    }
    let recorded = parse_octal_field(&block[148..156])?;
    let mut usum: u64 = 0;
    let mut ssum: i64 = 0;
    for (idx, &b) in block.iter().enumerate() {
        let eff = if (148..156).contains(&idx) { b' ' } else { b };
        usum += u64::from(eff);
        ssum += i64::from(eff as i8);
    }
    if recorded != usum && !(ssum >= 0 && recorded == (ssum as u64)) {
        return Err("invalid USTAR header checksum".to_string());
    }
    let typeflag = if block[156] == 0 { b'0' } else { block[156] };
    if typeflag != b'0' && typeflag != b'1' {
        return Err(format!("archive refuses symlinks and special member type '{}'", typeflag as char));
    }
    let linkname = parse_cstr_ascii(&block[157..257])?.to_string();
    if (typeflag == b'0' && !linkname.is_empty()) || (typeflag == b'1' && linkname.is_empty()) {
        return Err("invalid USTAR linkname for entry type".to_string());
    }
    let leaf = parse_cstr_ascii(&block[0..100])?;
    let prefix = if &block[257..262] == b"ustar" { parse_cstr_ascii(&block[345..500])? } else { "" };
    let name = if prefix.is_empty() { leaf.to_string() } else { format!("{prefix}/{leaf}") };
    let mode_u64 = parse_octal_field(&block[100..108])?;
    if (mode_u64 & !0o777) != 0 {
        return Err(format!("unsafe file mode {:o} on '{name}'", mode_u64));
    }
    let size = parse_octal_field(&block[124..136])?;
    if typeflag == b'1' && size != 0 {
        return Err("hardlink USTAR entry must have zero payload size".to_string());
    }
    Ok(Some(UstarMemberHeader {
        name,
        mode: u32::try_from(mode_u64).unwrap_or(0o644),
        size,
        typeflag,
        linkname,
    }))
}
