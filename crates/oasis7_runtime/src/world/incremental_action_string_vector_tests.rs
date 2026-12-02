use super::*;

pub(super) fn roles(swapped: bool) -> ActionEnvelope {
    let mut values: Vec<String> = [
        "重复", "", "b", "重复", "9", "2", "5", "1", "A", "x", "10", "末",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    if swapped {
        values.swap(1, 2);
    }
    ActionEnvelope {
        action: Action::ModuleReleaseBindRoles {
            operator_agent_id: " operator ".into(),
            target_agent_id: "target".into(),
            roles: values,
        },
        ..action()
    }
}
pub(super) fn inputs() -> VecDeque<ActionEnvelope> {
    let mut rows = VecDeque::from([roles(false)]);
    rows.extend(
        [
            Action::FormAlliance {
                proposer_agent_id: "alliance".into(),
                alliance_id: "group".into(),
                members: vec![],
                charter: "charter".into(),
            },
            Action::OpenGovernanceProposal {
                proposer_agent_id: "voter".into(),
                proposal_key: "prop".into(),
                title: "title".into(),
                description: "description".into(),
                options: vec!["yes".into(), "no".into()],
                voting_window_ticks: u64::MAX,
                quorum_weight: 1,
                pass_threshold_bps: u16::MAX,
            },
            Action::UpdateGameplayPolicy {
                operator_agent_id: "policy".into(),
                electricity_tax_bps: u16::MAX,
                data_tax_bps: 7,
                power_trade_fee_bps: 0,
                max_open_contracts_per_agent: 99,
                blocked_agents: vec!["b".into(), "a".into()],
                forbidden_location_ids: vec!["x".into(), "x".into()],
            },
            Action::UpdateRestrictedStarterClaimAdminRegistry {
                controller_account_id: "controller".into(),
                next_admin_account_ids: vec!["管理员".into()],
            },
        ]
        .into_iter()
        .map(|value| ActionEnvelope {
            action: value,
            ..action()
        }),
    );
    rows
}

#[test]
fn real_rooted_pending_string_vectors_match_original_order_and_stop_before_short_row() {
    // 21 trees, 96 fixed cells, 12+0+2+2+2+1 actual vector elements.
    for (cells, swap_original) in [(115, false), (115, true), (114, false)] {
        check_rooted_pending_actions(
            true,
            Some(Case {
                inputs: Inputs::StringVectors,
                cells,
                swap_original,
            }),
        );
    }
}
