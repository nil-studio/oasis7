//! Castagnoli CRC32C (reflected polynomial).
const fn table() -> [u32; 256] {
    let mut out = [0; 256];
    let mut i = 0;
    while i < 256 {
        let mut v = i as u32;
        let mut bit = 0;
        while bit < 8 {
            v = (v >> 1) ^ if v & 1 != 0 { 0x82f63b78 } else { 0 };
            bit += 1;
        }
        out[i] = v;
        i += 1;
    }
    out
}
const TABLE: [u32; 256] = table();
pub fn crc32c(parts: &[&[u8]]) -> u32 {
    let mut crc = !0u32;
    for part in parts {
        for byte in *part {
            crc = (crc >> 8) ^ TABLE[((crc ^ u32::from(*byte)) & 255) as usize];
        }
    }
    !crc
}
