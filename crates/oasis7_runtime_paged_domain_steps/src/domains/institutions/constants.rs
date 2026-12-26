//! Pure institutional governance and war declaration constants and cost helpers.

pub const GOVERNANCE_MIN_VOTING_WINDOW_TICKS: u64 = 1;
pub const GOVERNANCE_MAX_VOTING_WINDOW_TICKS: u64 = 1_440;
pub const GOVERNANCE_MIN_PASS_THRESHOLD_BPS: u16 = 5_000;
pub const GOVERNANCE_MAX_PASS_THRESHOLD_BPS: u16 = 10_000;
pub const WAR_MAX_INTENSITY: u32 = 10;
pub const WAR_MIN_ALLIANCE_MEMBERS: usize = 2;
pub const WAR_MAX_ALLIANCE_MEMBERS: usize = 16;

const WAR_DECLARE_BASE_ELECTRICITY_COST: i64 = 12;
const WAR_DECLARE_ELECTRICITY_COST_PER_INTENSITY: i64 = 4;
const WAR_DECLARE_BASE_DATA_COST: i64 = 8;
const WAR_DECLARE_DATA_COST_PER_INTENSITY: i64 = 3;

pub fn canonical_alliance_id(id: &str) -> &str {
    id.trim()
}

pub fn war_mobilization_costs(intensity: u32) -> (i64, i64) {
    let intensity = i64::from(intensity.max(1));
    let electricity = WAR_DECLARE_BASE_ELECTRICITY_COST
        .saturating_add(intensity.saturating_mul(WAR_DECLARE_ELECTRICITY_COST_PER_INTENSITY));
    let data = WAR_DECLARE_BASE_DATA_COST
        .saturating_add(intensity.saturating_mul(WAR_DECLARE_DATA_COST_PER_INTENSITY));
    (electricity, data)
}

#[cfg(test)]
#[test]
fn canonical_alliance_id_preserves_key_and_empty_semantics() {
    assert_eq!(
        canonical_alliance_id("  sample-alliance  "),
        "sample-alliance"
    );
    assert_eq!(canonical_alliance_id("sample-alliance"), "sample-alliance");
    assert_eq!(canonical_alliance_id(" "), "");
}
