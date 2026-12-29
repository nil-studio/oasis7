use super::TallyChoice;

#[test]
fn ties_use_the_same_lexical_winner_for_any_read_order() {
    for names in [["b", "a", "aa"], ["aa", "a", "b"], ["a", "b", "aa"]] {
        let mut choice = TallyChoice::default();
        for name in names {
            choice.observe(name, 7);
        }
        assert_eq!(choice.finish(21, 3333, 21), (Some("a"), 7, true));
    }
}

#[test]
fn quorum_and_threshold_are_inclusive_and_require_votes() {
    assert_eq!(TallyChoice::default().finish(0, 0, 0), (None, 0, false));
    let mut zero = TallyChoice::default();
    zero.observe("a", 0);
    assert_eq!(zero.finish(0, 0, 0), (Some("a"), 0, false));
    for (quorum, threshold, passed) in [(10, 6000, true), (11, 6000, false), (10, 6001, false)] {
        let mut choice = TallyChoice::default();
        choice.observe("a", 4);
        choice.observe("z", 6);
        assert_eq!(choice.finish(quorum, threshold, 10), (Some("z"), 6, passed));
    }
    let mut wide = TallyChoice::default();
    wide.observe("option", u64::MAX);
    assert_eq!(
        wide.finish(u64::MAX, 10_000, u64::MAX),
        (Some("option"), u64::MAX, true)
    );
}

#[test]
fn paged_comparison_charges_the_shorter_byte_length_before_observing() {
    let mut choice = TallyChoice::default();
    assert_eq!(choice.comparison_bytes("站"), 0);
    choice.observe("站", 2);
    assert_eq!(choice.comparison_bytes("ab"), 4);
    choice.observe("ab", 1);
    assert_eq!(choice.comparison_bytes("abcd"), 6);
}
