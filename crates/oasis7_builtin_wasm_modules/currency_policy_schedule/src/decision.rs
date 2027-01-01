//! The host pins governance, the complete policy and the staged view.
//! For Project, read that epoch's existing config and call currency.epoch_issuance
//! in project mode. Append only its Projection, propagating failures in order.
//! Schedule still needs host validation, including effective_epoch > now.
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Proposal {
    Missing,
    Approved,
    Applied,
    Other,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Read {
    Initial { amount: String },
    Total { amount: String },
    Genesis { exists: bool },
    Circulating { amount: String },
    Issued { epoch: u64, exists: bool },
    Projection { total_supply: String },
    Scheduled { exists: bool },
    ScheduledProposal { exists: bool },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Input {
    now: u64,
    proposal_id: u64,
    proposal: Proposal,
    symbol: String,
    decimals: u8,
    initial_supply: String,
    #[serde(deserialize_with = "Option::deserialize")]
    max_supply: Option<String>,
    min_rate_bps: u32,
    max_rate_bps: u32,
    base_rate_bps: u32,
    target_stake_ratio_bps: u32,
    stake_feedback_gain_bps: u32,
    epochs_per_year: u32,
    split_bps: [u32; 4],
    burn_bps: [u32; 3],
    reads: Vec<Read>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Projection {
    epoch: u64,
    total_supply: String,
    circulating_supply: String,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    InvalidPrefix,
    InvalidAmount,
    Denied { reason: &'static str },
    ReadInitial,
    ReadTotal,
    ReadGenesis,
    ReadCirculating,
    ReadIssued { epoch: u64 },
    Project(Projection),
    ReadScheduled { effective_epoch: u64 },
    ReadScheduledProposal { proposal_id: u64 },
    Schedule { effective_epoch: u64 },
}

fn amount(s: &str) -> Result<u128, Decision> {
    if s.len() > 39 {
        return Err(Decision::InvalidAmount);
    }
    let n = s.parse::<u128>().ok().filter(|n| n.to_string() == s);
    n.ok_or(Decision::InvalidAmount)
}

fn evaluate(i: &Input, reads: &mut std::slice::Iter<'_, Read>) -> Result<u64, Decision> {
    use self::{Decision::*, Read as R};
    let deny = |reason| Denied { reason };
    match i.proposal {
        _ if i.proposal_id == 0 => return Err(deny("zero_proposal")),
        Proposal::Missing => return Err(deny("missing_proposal")),
        Proposal::Other => return Err(deny("ineligible_proposal")),
        _ if i.symbol.trim().is_empty() => return Err(deny("empty_symbol")),
        _ if i.decimals > 18 => return Err(deny("decimals")),
        _ => {}
    }
    let initial = amount(&i.initial_supply)?;
    let cap = i.max_supply.as_deref().map(amount).transpose()?;
    match cap {
        Some(n) if n < initial => return Err(deny("cap_below_initial")),
        _ if i.min_rate_bps > i.max_rate_bps => return Err(deny("rate_bounds")),
        _ if !(i.min_rate_bps..=i.max_rate_bps).contains(&i.base_rate_bps) => {
            return Err(deny("base_rate"));
        }
        _ if i.max_rate_bps > 10_000 => return Err(deny("max_rate")),
        _ if i.target_stake_ratio_bps > 10_000 => return Err(deny("stake_target")),
        _ if i.stake_feedback_gain_bps > 10_000 => return Err(deny("feedback_gain")),
        _ if i.epochs_per_year == 0 => return Err(deny("zero_frequency")),
        _ if i.split_bps.iter().any(|&n| n > 10_000) => return Err(deny("split_bounds")),
        _ if i.split_bps.iter().sum::<u32>() != 10_000 => return Err(deny("split_sum")),
        _ if i.burn_bps.iter().any(|&n| n > 10_000) => return Err(deny("burn_bounds")),
        _ => {}
    }
    match reads.next() {
        None => return Err(ReadInitial),
        Some(R::Initial { amount: n }) if amount(n)? == initial => {}
        Some(R::Initial { .. }) => return Err(deny("initial_changed")),
        _ => return Err(InvalidPrefix),
    }
    let effective_epoch = i.now.saturating_add(2);
    if let Some(limit) = cap {
        let mut total = match reads.next() {
            None => return Err(ReadTotal),
            Some(R::Total { amount: n }) => amount(n)?,
            _ => return Err(InvalidPrefix),
        };
        if limit < total {
            return Err(deny("cap_below_total"));
        }
        match reads.next() {
            None => return Err(ReadGenesis),
            Some(R::Genesis { exists: false }) => {}
            Some(R::Genesis { exists: true }) => {
                let circulating = match reads.next() {
                    None => return Err(ReadCirculating),
                    Some(R::Circulating { amount: n }) => amount(n)?,
                    _ => return Err(InvalidPrefix),
                };
                for epoch in i.now.max(1)..effective_epoch {
                    match reads.next() {
                        None => return Err(ReadIssued { epoch }),
                        Some(R::Issued { epoch: e, exists: true }) if *e == epoch => continue,
                        Some(R::Issued { epoch: e, exists: false }) if *e == epoch => {}
                        _ => return Err(InvalidPrefix),
                    }
                    total = match reads.next() {
                        None => {
                            return Err(Project(Projection {
                                epoch,
                                total_supply: total.to_string(),
                                circulating_supply: circulating.to_string(),
                            }));
                        }
                        Some(R::Projection { total_supply }) => amount(total_supply)?,
                        _ => return Err(InvalidPrefix),
                    };
                }
            }
            _ => return Err(InvalidPrefix),
        }
        if total > limit {
            return Err(deny("cap_below_projection"));
        }
    }
    match reads.next() {
        None => return Err(ReadScheduled { effective_epoch }),
        Some(R::Scheduled { exists: true }) => return Err(deny("epoch_scheduled")),
        Some(R::Scheduled { exists: false }) => {}
        _ => return Err(InvalidPrefix),
    }
    let proposal_id = i.proposal_id;
    match reads.next() {
        None => Err(ReadScheduledProposal { proposal_id }),
        Some(R::ScheduledProposal { exists: true }) => Err(deny("proposal_scheduled")),
        Some(R::ScheduledProposal { exists: false }) => Ok(effective_epoch),
        _ => Err(InvalidPrefix),
    }
}

pub fn decide(input: Input) -> Decision {
    let mut reads = input.reads.iter();
    match evaluate(&input, &mut reads) {
        _ if reads.next().is_some() => Decision::InvalidPrefix,
        Ok(effective_epoch) => Decision::Schedule { effective_epoch },
        Err(d) => d,
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision::*, Input, decide};
    use serde_json::{Value, json};
    fn policy(reads: Value) -> Input {
        serde_json::from_value(json!({
            "now":4,"proposal_id":9,"proposal":"applied","symbol":"OC","decimals":9,
            "initial_supply":"100","max_supply":"200","min_rate_bps":200,"max_rate_bps":800,
            "base_rate_bps":400,"target_stake_ratio_bps":6000,"stake_feedback_gain_bps":1000,
            "epochs_per_year":365,"split_bps":[6000,2000,1500,500],"burn_bps":[3000,5000,2000],
            "reads":reads
        }))
        .unwrap()
    }
    #[test]
    fn proposal_before_bounds() {
        let mut i = policy(json!([]));
        i.proposal_id = 0;
        i.decimals = 19;
        assert_eq!(decide(i), Denied { reason: "zero_proposal" });
    }
    #[test]
    fn split_before_burn() {
        let mut i = policy(json!([]));
        i.split_bps = [0; 4];
        i.burn_bps = [u32::MAX; 3];
        assert_eq!(decide(i), Denied { reason: "split_sum" });
    }
    #[test]
    fn uncapped_skips_supply() {
        let mut i = policy(json!([{"kind":"initial","amount":"100"},
            {"kind":"scheduled","exists":false},{"kind":"scheduled_proposal","exists":false}]));
        i.max_supply = None;
        assert_eq!(decide(i), Schedule { effective_epoch: 6 });
    }
    #[test]
    fn reject_extra_read() {
        let i = policy(json!([{"kind":"initial","amount":"90"},{"kind":"total","amount":"150"}]));
        assert_eq!(decide(i), InvalidPrefix);
    }
    #[test]
    fn finish_projection_before_cap_check() {
        let i = policy(json!([
            {"kind":"initial","amount":"100"},{"kind":"total","amount":"200"},
            {"kind":"genesis","exists":true},{"kind":"circulating","amount":"150"},
            {"kind":"issued","epoch":4,"exists":false},{"kind":"projection","total_supply":"201"}
        ]));
        assert_eq!(decide(i), ReadIssued { epoch: 5 });
    }
    #[test]
    fn canonical_amounts_only() {
        assert_eq!(super::amount("010"), Err(InvalidAmount));
        assert_eq!(super::amount(&u128::MAX.to_string()), Ok(u128::MAX));
    }

    #[test]
    fn projected_supply_and_collision_precedence() {
        let mut reads = json!([
            {"kind":"initial","amount":"100"},{"kind":"total","amount":"160"},
            {"kind":"genesis","exists":true},{"kind":"circulating","amount":"150"},
            {"kind":"issued","epoch":4,"exists":false},{"kind":"projection","total_supply":"201"},
            {"kind":"issued","epoch":5,"exists":true}
        ]);
        assert_eq!(decide(policy(reads.clone())), Denied { reason: "cap_below_projection" });
        reads[5]["total_supply"] = json!("200");
        reads.as_array_mut().unwrap().push(json!({"kind":"scheduled","exists":true}));
        assert_eq!(decide(policy(reads.clone())), Denied { reason: "epoch_scheduled" });
        reads[7]["exists"] = json!(false);
        reads.as_array_mut().unwrap().push(json!({"kind":"scheduled_proposal","exists":true}));
        assert_eq!(decide(policy(reads)), Denied { reason: "proposal_scheduled" });
    }

    #[test]
    fn saturated_delay_is_still_subject_to_host_publication_checks() {
        let mut i = policy(json!([
            {"kind":"initial","amount":"100"},{"kind":"total","amount":"160"},
            {"kind":"genesis","exists":false},{"kind":"scheduled","exists":false},
            {"kind":"scheduled_proposal","exists":false}
        ]));
        i.now = u64::MAX;
        assert_eq!(decide(i), Schedule { effective_epoch: u64::MAX });
    }
}
