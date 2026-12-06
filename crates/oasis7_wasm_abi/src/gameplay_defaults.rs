/// Allocation-free shared seed default; the original Serde callback remains the source.
/// Shared-seed consumer and transition closure: #8335.
pub fn gameplay_min_players_default() -> u16 {
    super::default_gameplay_min_players()
}

#[cfg(test)]
mod tests {
    use crate::{GameplayContract, GameplayModuleKind, gameplay_min_players_default};

    #[test]
    fn gameplay_min_players_owner_preserves_serde_and_default_contracts() {
        let absent: GameplayContract = serde_json::from_str(r#"{"kind":"war"}"#).unwrap();
        let explicit: GameplayContract =
            serde_json::from_str(r#"{"kind":"war","min_players":1}"#).unwrap();
        assert_eq!(absent, explicit);
        assert_eq!(absent.kind, GameplayModuleKind::War);
        assert_eq!(absent.min_players, 1);
        assert_eq!(absent.min_players, gameplay_min_players_default());
        assert_eq!(
            GameplayContract::default().min_players,
            gameplay_min_players_default()
        );
        let zero: GameplayContract =
            serde_json::from_str(r#"{"kind":"war","min_players":0}"#).unwrap();
        assert_eq!(zero.min_players, 0);
        let maximum: GameplayContract =
            serde_json::from_str(r#"{"kind":"war","min_players":65535}"#).unwrap();
        assert_eq!(maximum.min_players, u16::MAX);
        assert!(
            serde_json::from_str::<GameplayContract>(r#"{"kind":"war","min_players":65536}"#)
                .is_err()
        );
        assert_eq!(
            serde_json::to_value(&absent).unwrap()["min_players"],
            serde_json::json!(1)
        );
    }
}
