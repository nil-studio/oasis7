use super::{parse_oc_amount_adapter, parse_oc_amount_u128};

#[test]
fn parses_atomic_u128_and_human_decimal_oc_amounts() {
    assert_eq!(
        parse_oc_amount_u128("100000000", "--amount").unwrap(),
        100_000_000
    );
    assert_eq!(
        parse_oc_amount_u128("0.1oc", "--amount").unwrap(),
        100_000_000
    );
    assert_eq!(
        parse_oc_amount_u128("325 OC", "--amount").unwrap(),
        325_000_000_000
    );
    assert_eq!(
        parse_oc_amount_u128("10000000000oc", "--amount").unwrap(),
        10_000_000_000_000_000_000_u128
    );
    assert_eq!(
        parse_oc_amount_adapter("0.1oc", "--amount").unwrap(),
        100_000_000
    );
    assert!(parse_oc_amount_u128("0.1234567891oc", "--amount").is_err());
}
