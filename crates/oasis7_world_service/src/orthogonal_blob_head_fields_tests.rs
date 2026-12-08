use super::*;
use std::collections::HashMap;

#[test]
fn native_closed_fields_match_the_original_map_for_duplicates_case_and_get_scope() {
    // Frozen original vocabulary and insertion rule, independent of NAMES.
    let known = [
        "host",
        "content-length",
        "transfer-encoding",
        "content-encoding",
        "origin",
        "x-oasis7-signed-request",
        "x-oasis7-session-certificate",
        "x-oasis7-upload-token",
        "access-control-request-method",
        "access-control-request-headers",
        "content-type",
    ];
    for data in [false, true] {
        let mut original = HashMap::new();
        let mut actual = HeadFields::new();
        for (name, value) in [
            ("Host", "one"),
            ("unknown", "ignored"),
            ("CONTENT-TYPE", "a"),
            ("content-type", "b"),
            ("HOST", "two"),
            ("Origin", "https://a"),
            ("origin", "https://b"),
        ] {
            let expected = known
                .iter()
                .find(|key| name.eq_ignore_ascii_case(key))
                .filter(|key| data || **key != "content-type")
                .and_then(|key| original.insert(*key, value));
            assert_eq!(actual.insert_native(name, value, data), expected);
            for key in known {
                assert_eq!(actual.get(key), original.get(key));
                assert_eq!(actual.contains_key(key), original.contains_key(key));
            }
        }
        assert_eq!(actual.get("Host"), None);
        assert!(!actual.contains_key("unknown"));
    }
}
