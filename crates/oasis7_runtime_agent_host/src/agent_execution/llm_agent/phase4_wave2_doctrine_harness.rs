//! Phase-4 Wave P4-2 6-slot `OperationalDoctrineCardV1` Harness prompt assembly (`#11109`).
use super::*;
use oasis7_agent_api::phase4_veteran_corridor_reputation::{
    DoctrineCardStateV1 as St, HARNESS_MEMORY_TOTAL_BUDGET_BYTES as MEM_CAP,
    OperationalDoctrineCardV1 as Card, Phase4Wave2RuleModeV1 as Mode,
};
use std::sync::{Arc, Mutex};
type SyncDeck = Option<(Mode, Vec<Card>, u64)>;
#[derive(Clone, Debug, Default)]
pub struct Phase4Wave2DoctrineSyncHandle(Arc<Mutex<SyncDeck>>);
impl Phase4Wave2DoctrineSyncHandle {
    pub fn push(&self, mode: Mode, cards: Vec<Card>, owner_gen: u64) {
        if let Ok(mut g) = self.0.lock() {
            *g = Some((mode, cards, owner_gen.max(1)));
        }
    }
}
fn clip_utf8(s: &str, mut max: usize) -> &str {
    while max < s.len() && max > 0 && !s.is_char_boundary(max) {
        max -= 1;
    }
    &s[..max.min(s.len())]
}
fn active_deck(m: Mode, d: &BTreeMap<u8, Card>) -> Vec<&Card> {
    if !m.is_active() {
        return Vec::new();
    }
    d.values().filter(|c| c.state == St::Active).collect()
}
impl<C: LlmCompletionClient> LlmAgentBehavior<C> {
    pub fn doctrine_sync_handle(&self) -> Phase4Wave2DoctrineSyncHandle {
        self.doctrine_sync.clone()
    }
    pub(super) fn pull_synced_phase4_wave2_doctrines(&mut self) {
        if let Some((m, c, og)) = self.doctrine_sync.0.lock().ok().and_then(|mut g| g.take()) {
            self.configure_phase4_wave2_doctrines(m, c, og);
        }
    }
    pub fn configure_phase4_wave2_doctrines(&mut self, mode: Mode, cards: Vec<Card>, og_in: u64) {
        let og = og_in.max(1);
        let ok = |c: &Card| c.owner_generation == og && usize::from(c.slot_index) < 6;
        let next: BTreeMap<_, _> = cards
            .into_iter()
            .filter(ok)
            .map(|c| (c.slot_index, c))
            .collect();
        let (pm, pd) = (
            self.phase4_wave2_doctrine_mode,
            &self.phase4_wave2_doctrine_cards,
        );
        if self.doctrine_owner_generation != og || active_deck(pm, pd) != active_deck(mode, &next) {
            self.active_execute_until = None;
        }
        self.phase4_wave2_doctrine_mode = mode;
        self.doctrine_owner_generation = og;
        self.phase4_wave2_doctrine_cards = next;
    }
    fn active_sorted_cards(&self) -> Vec<Card> {
        let (m, d) = (
            self.phase4_wave2_doctrine_mode,
            &self.phase4_wave2_doctrine_cards,
        );
        let mut v: Vec<Card> = active_deck(m, d).into_iter().cloned().collect();
        v.sort_by_key(|c| (!c.pinned, c.slot_index));
        v
    }
    pub(super) fn active_veteran_doctrines_for_prompt_payload(&self) -> Option<serde_json::Value> {
        let cards = self.active_sorted_cards();
        (!cards.is_empty()).then(|| serde_json::json!(cards))
    }
    pub(super) fn memory_digest_with_veteran_doctrines_for_prompt(&self, digest: &str) -> String {
        let (base, mut cards) = (
            Self::memory_digest_for_prompt(digest),
            self.active_sorted_cards(),
        );
        while !cards.is_empty() {
            let raw = serde_json::to_string(&cards).unwrap_or_default();
            let pfx = format!("veteran_doctrines={raw}; memory=");
            if pfx.len() <= MEM_CAP {
                return format!("{pfx}{}", clip_utf8(&base, MEM_CAP - pfx.len()));
            }
            cards.pop();
        }
        if self.phase4_wave2_doctrine_mode.is_active() {
            return clip_utf8(&base, MEM_CAP).into();
        }
        base
    }
}
#[cfg(test)]
mod tests {
    use super::{execution_controls::ActiveExecuteUntil as Ex, *};
    use oasis7_model_provider::{LlmCompletionRequest as Req, LlmCompletionResult as Res};
    struct Noop;
    impl LlmCompletionClient for Noop {
        fn complete(&self, _: &Req) -> Result<Res, LlmClientError> {
            Err(LlmClientError::EmptyChoice)
        }
    }
    #[test]
    fn live_sync_handle_updates_registered_behavior_and_clears_execute_until_on_invalidation() {
        let env = |k: &str| {
            matches!(k, "OASIS7_LLM_BASE_URL" | "OASIS7_LLM_API_KEY")
                .then(|| "http://127.0.0.1:1".into())
        };
        let cfg = LlmAgentConfig::from_toml_and_env_for_agent("t", "", "ag-1", env).unwrap();
        let mut beh = LlmAgentBehavior::new("ag-1", cfg, Noop);
        let h = beh.doctrine_sync_handle();
        let mut card: Card = serde_json::from_str(r#"{"slot_index":0,"owner_generation":1,"doctrine_kind":"storm_hardened_hauler","trigger_receipt_refs":["r1","r2","r3"],"preferred_posture":"p","tradeoff_constraint":"t","pinned":true,"state":"active","unlocked_at_tick":10}"#).unwrap();
        assert_eq!(card.extra_wake_cadence_privilege(), 0);
        let md = |b: &LlmAgentBehavior<_>| b.memory_digest_with_veteran_doctrines_for_prompt("m");
        h.push(Mode::ActiveV1, vec![card.clone()], 1);
        beh.pull_synced_phase4_wave2_doctrines();
        assert!(md(&beh).starts_with("veteran_doctrines="));
        let obs: Observation = serde_json::from_value(serde_json::json!({"time":1,"agent_id":"ag-1","pos":{"x_cm":0,"y_cm":0,"z_cm":0},"self_resources":oasis7_agent_api::world_resource::ResourceStock::default(),"visibility_range_cm":1,"visible_agents":[],"visible_locations":[]})).unwrap();
        let act = Action::MoveAgent {
            agent_id: "ag-1".into(),
            to: "l".into(),
        };
        beh.active_execute_until = Some(Ex::from_auto_reentry(act, &obs, 3));
        h.push(Mode::ActiveV1, vec![card.clone()], 1);
        beh.pull_synced_phase4_wave2_doctrines();
        assert!(beh.active_execute_until.is_some());
        card.unlocked_at_tick = 11;
        h.push(Mode::ActiveV1, vec![card.clone()], 1);
        beh.pull_synced_phase4_wave2_doctrines();
        assert!(beh.active_execute_until.is_none());
        card.state = St::Muted;
        h.push(Mode::ActiveV1, vec![card], 1);
        beh.pull_synced_phase4_wave2_doctrines();
        assert_eq!(md(&beh), "m");
        h.push(Mode::ActiveV1, Vec::new(), 2);
        beh.pull_synced_phase4_wave2_doctrines();
        assert!(beh.active_veteran_doctrines_for_prompt_payload().is_none());
    }
}
