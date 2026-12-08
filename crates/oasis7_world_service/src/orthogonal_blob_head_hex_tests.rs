use super::*;
use std::convert::Infallible;
fn original(value: &[u8], limit: usize) -> Result<Vec<u8>, u16> {
    if value.len() > limit * 2 {
        return Err(413);
    }
    if !value.len().is_multiple_of(2)
        || !value
            .iter()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(b))
    {
        return Err(400);
    }
    hex::decode(value).map_err(|_| 400)
}
fn collect(value: &[u8], limit: usize, split: usize) -> Result<Vec<u8>, u16> {
    let mut decoder = HexField::new(limit);
    let mut bytes = Vec::new();
    // Fragment boundaries must not reset nibble, invalid or length state.
    for fragment in [&value[..split], &value[split..]] {
        for &byte in fragment {
            decoder
                .feed(byte, |byte| {
                    bytes.push(byte);
                    Ok::<(), Infallible>(())
                })
                .unwrap();
        }
    }
    decoder.finish()?;
    Ok(bytes)
}
#[test]
fn every_byte_and_fragment_boundary_match_the_frozen_original_decoder() {
    let mut cases = vec![
        Vec::new(),
        b"0".to_vec(),
        b"00".to_vec(),
        b"deadbeef".to_vec(),
    ];
    for byte in 0..=255 {
        cases.push(vec![b'0', byte]);
        cases.push(vec![byte, b'0', b'0']);
    }
    for value in cases {
        for limit in [0, 1, 2, 4] {
            let expected = original(&value, limit);
            for split in 0..=value.len() {
                assert_eq!(
                    collect(&value, limit, split),
                    expected,
                    "{value:?}/{limit}/{split}"
                );
            }
        }
    }
}
#[test]
fn original_long_invalid_and_odd_fields_keep_length_as_the_first_business_error() {
    for limit in [32, 256, 4096] {
        for value in [
            vec![b'a'; 2 * limit],
            vec![b'a'; 2 * limit + 1],
            vec![b'X'; 2 * limit + 2],
            vec![b'X'; 2 * limit - 1],
        ] {
            let expected = original(&value, limit);
            for split in [0, 1, value.len() / 2, value.len()] {
                assert_eq!(collect(&value, limit, split), expected);
            }
        }
    }
}
#[test]
fn actual_fallible_destination_rejects_before_the_failed_write() {
    let mut decoder = HexField::new(2);
    let mut emitted = Vec::new();
    decoder
        .feed(b'a', |_| Err("must not emit half byte"))
        .unwrap();
    decoder
        .feed(b'b', |byte| {
            emitted.push(byte);
            Ok::<(), &str>(())
        })
        .unwrap();
    decoder
        .feed(b'c', |_| Err("must not emit half byte"))
        .unwrap();
    assert_eq!(
        decoder.feed(b'd', |_| Err("destination cancelled")),
        Err("destination cancelled")
    );
    assert_eq!(emitted, [0xab]);
    assert_eq!(decoder.finish(), Err(503));
    decoder
        .feed(b'e', |_| -> Result<(), &str> {
            panic!("poisoned destination")
        })
        .unwrap();
    decoder
        .feed(b'f', |_| -> Result<(), &str> {
            panic!("poisoned destination")
        })
        .unwrap();
    assert_eq!(decoder.finish(), Err(503));
    // A caller discards the private field candidate on the outer control error;
    // finish is a business check, not a publication/authority token.
}
