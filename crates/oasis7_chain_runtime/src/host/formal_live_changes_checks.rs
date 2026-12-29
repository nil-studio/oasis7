//! Exercise the projection verifier on the page authenticated by the live test.
use oasis7_game_client_formal_verifier::formal_business::VerifiedFormalChangesCursorV1;
use oasis7_world_projection::{
    codec::ChangesPage,
    formal_read::{FormalReadVerifier, verify_changes_page},
};

pub(super) fn assert_qualified_empty_range(
    verifier: &mut FormalReadVerifier,
    cursor: &VerifiedFormalChangesCursorV1,
    signed_page: &ChangesPage,
    reader_key: &str,
) {
    let before = verifier.anchor_ref().unwrap();
    let other_reader = crate::formal_read_fixtures::public(93);
    for (authority, reader) in [
        ("another-authority", reader_key),
        ("test-authority", other_reader.as_str()),
    ] {
        let error =
            verify_changes_page(verifier, cursor, authority, signed_page, reader).unwrap_err();
        assert_eq!(
            error,
            "HistoryUnavailable: formal Changes source cursor authority/audience/head mismatch"
        );
        assert_eq!(verifier.anchor_ref().unwrap(), before);
    }
    let page =
        verify_changes_page(verifier, cursor, "test-authority", signed_page, reader_key).unwrap();
    assert!(page.changes().is_empty());
    assert_eq!(page.next_cursor().cursor(), cursor.cursor());
}
