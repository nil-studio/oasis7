use super::ResolvedAgentOwnerSourceId;

#[test]
fn starter_source_match_preserves_exact_formatted_decimal() {
    let source = ResolvedAgentOwnerSourceId::Starter {
        agent_id: "agent:with:colon",
        claimed_at: 0,
    };
    assert!(source.matches("starter_claim:agent:with:colon:0"));
    assert!(!source.matches("starter_claim:agent:with:colon:00"));
    assert!(!source.matches("starter_claim:agent:with:colon:1"));
    assert_eq!(
        source.formatted_len(),
        Some("starter_claim:agent:with:colon:0".len())
    );
}

#[test]
fn manufactured_source_match_preserves_exact_digest() {
    let digest = "ab".repeat(32);
    let source = ResolvedAgentOwnerSourceId::Manufactured {
        acquired_event_digest: &digest,
    };
    let expected = format!("manufactured_claim:{digest}");
    assert!(source.matches(&expected));
    assert!(!source.matches(&format!("manufactured_claim:{digest}0")));
    assert_eq!(source.formatted_len(), Some(expected.len()));
}
