#![cfg(all(unix, not(target_arch = "wasm32")))]
#![cfg_attr(not(feature = "test_tier_full"), allow(dead_code, unused_imports))]
#[path = "support/incremental_main_token_policy_fixture.rs"]
mod incremental_main_token_policy_fixture;
use incremental_main_token_policy_fixture::{ctx, physical, scan, source, state_error};
use oasis7_distfs_incremental::incremental_page_store::{IncrementalPageStore, PageCompression};
use oasis7_formal_protocol::{
    incremental_execution::*, incremental_state::*, incremental_value::*,
};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, ReservedValue};
use oasis7_runtime::{
    WorldState, incremental_field_member::*, incremental_field_read::*,
    incremental_main_token_policy_records::*,
};
#[path = "support/incremental_inventory_fixture.rs"]
mod fixture;
use fixture::{Directory, logical};

fn limits() -> MemberRecordLimitsV1 {
    MemberRecordLimitsV1 {
        semantic_bytes: 4096,
        payload_bytes: 1 << 20,
        record_bytes: 2 << 20,
    }
}
fn seed(store: &IncrementalPageStore, memory: &MemoryBudget, source: &WorldState) -> RootSetV1 {
    let _caller = memory.reserve(256 << 10, MemoryClass::Ordinary).unwrap();
    let mut writer = store.value_session(physical());
    let mut rows = Vec::with_capacity(24);
    let mut work = MainTokenPolicyWorkV1 {
        cells_remaining: 105,
        max_pending_node_bytes: 2 << 20,
    };
    prepare_main_token_policy_genesis_v1(
        source,
        &mut MemberRecordWriteContext {
            sink: &mut writer,
            memory,
            io: &mut logical(),
            key_work: &mut SemanticKeyBudget {
                bytes_remaining: 1 << 20,
            },
            limits: limits(),
            cancelled: || false,
        },
        &mut work,
        &mut |row| {
            assert!(rows.len() < 24);
            rows.push(row);
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(work.cells_remaining, 0);
    assert_eq!(rows.len(), 16);
    let mut roots = RootSetV1::empty("main-token-policy-test".into(), [0x40; 32]).unwrap();
    for ns in [
        StateNamespaceV1::Business,
        StateNamespaceV1::Authorization,
        StateNamespaceV1::Scheduler,
    ] {
        let state = store
            .state_session(physical(), MemoryClass::Ordinary)
            .unwrap();
        let mut writes = rows
            .iter()
            .filter(|row| row.namespace == ns)
            .map(|row| StateWriteV1 {
                key: row.mutation.key.clone(),
                before: None,
                after: row.mutation.after,
            })
            .collect::<Vec<_>>();
        writes.sort_by(|a, b| a.key.cmp(&b.key));
        let delta = memory
            .reserve(8 << 20, MemoryClass::Ordinary)
            .unwrap()
            .retain(
                StateDeltaV1::build(StateRootV1::empty(ns).unwrap(), writes, &state, 2 << 20)
                    .unwrap(),
            );
        writer.put_state_pages(&delta, memory).unwrap();
        *roots.state.iter_mut().find(|r| r.namespace == ns).unwrap() = delta.after.clone();
    }
    roots
}

fn config_expected(
    next: bool,
) -> Vec<(
    MainTokenConfigColumnV1,
    MainTokenPolicyValueV1,
    &'static str,
)> {
    use MainTokenConfigColumnV1 as C;
    use MainTokenPolicyValueV1 as V;
    let mut cells = vec![
        (
            C::Symbol,
            V::Text {
                utf8_bytes: if next { 0 } else { 4 },
            },
            if next { "" } else { " Ω " },
        ),
        (C::Decimals, V::Unsigned(if next { 0 } else { 255 }), ""),
        (
            C::InitialSupply,
            V::Unsigned128(if next { 0 } else { u128::from(u64::MAX) }),
            "",
        ),
        (
            C::MaxSupply,
            if next { V::Unit } else { V::Unsigned128(0) },
            "",
        ),
    ];
    for (c, n) in [
        (C::BaseRateBps, 1),
        (C::MinRateBps, 2),
        (C::MaxRateBps, 3),
        (C::TargetStakeRatioBps, 4),
        (C::StakeFeedbackGainBps, 5),
        (C::EpochsPerYear, u64::from(u32::MAX)),
        (C::StakingRewardBps, 6),
        (C::NodeServiceRewardBps, 7),
        (C::EcosystemPoolBps, 8),
        (C::SecurityReserveBps, 9),
        (C::GasBaseFeeBurnBps, 10),
        (C::SlashBurnBps, 11),
        (C::ModuleFeeBurnBps, 12),
    ] {
        cells.push((c, V::Unsigned(n), ""))
    }
    cells.push((
        C::TxBaseFee,
        if next { V::Unit } else { V::Unsigned128(13) },
        "",
    ));
    cells.push((
        C::MinAccountExistentialDeposit,
        if next { V::Unit } else { V::Unsigned128(14) },
        "",
    ));
    cells
}
#[test]
fn all_original_policy_fields_cold_recover_without_source() {
    exercise_all_original_policy_fields_cold_recover(&[PageCompression::Raw]);
}

#[cfg(feature = "test_tier_full")]
#[test]
fn all_original_policy_fields_cold_recover_without_source_zstd() {
    exercise_all_original_policy_fields_cold_recover(&[PageCompression::Zstd]);
}

fn exercise_all_original_policy_fields_cold_recover(compressions: &[PageCompression]) {
    use MainTokenPolicyCellV1 as Cell;
    use MainTokenPolicyColumnV1 as C;
    use MainTokenPolicyKeyV1 as K;
    use MainTokenPolicyValueV1 as V;
    for &compression in compressions {
        let directory = Directory::new();
        let path = directory.0.join("cold");
        let roots = {
            let memory = MemoryBudget::new(64 << 20, 8 << 20).unwrap();
            let store = IncrementalPageStore::create(&path, memory.clone(), compression).unwrap();
            seed(&store, &memory, &source())
        };
        let memory = MemoryBudget::new(8 << 20, 4 << 20).unwrap();
        let store =
            IncrementalPageStore::open(&path, memory.clone(), compression, MemoryClass::Recovery)
                .unwrap();
        let mut state = store
            .state_session(physical(), MemoryClass::Recovery)
            .unwrap();
        if !cfg!(feature = "test_tier_full") {
            state = state.with_read_memo(128, 512 << 10).unwrap();
        }
        let values = store.value_session(physical());
        let mut io = logical();
        let mut keys = SemanticKeyBudget {
            bytes_remaining: 1 << 20,
        };
        let mut context = ctx!(
            &roots.state[0],
            &state,
            &values,
            &memory,
            MemoryClass::Recovery,
            &mut io,
            &mut keys
        );
        let family = qualify_main_token_policy_family_v1(
            &roots,
            &mut context,
            &mut scan(),
            &mut scan(),
            &mut 8192,
            1 << 20,
        )
        .unwrap();
        assert_eq!(family.record_counts(), [1, 1, 1, 2, 1]);
        eprintln!(
            "bootstrap {compression:?}: state={:?} values={:?}",
            state.remaining_io().unwrap(),
            values.remaining_io().unwrap()
        );
        let _oracle = memory.reserve(512 << 10, MemoryClass::Recovery).unwrap();
        // Full family qualification and opens retain one continuous 2M session.
        // Each public point oracle below is a distinct bounded operation in the
        // same Recovery pool. Their cumulative physical work is reported separately.
        let mut point_totals = [0u64; 4];
        for key in [
            K::Config,
            K::Bucket(""),
            K::Issuance(7),
            K::Grant(" raw grant "),
            K::Grant("none"),
            K::Scheduled(9),
        ] {
            context.root = roots
                .state
                .iter()
                .find(|r| r.namespace == key.kind().namespace())
                .unwrap();
            let proof =
                open_qualified_main_token_policy_record_v1(key, &roots, &family, &mut context)
                    .unwrap()
                    .unwrap();
            let mut cells = vec![(Cell::Record, V::Unit, "")];
            match key {
                K::Config => cells.extend(
                    config_expected(false)
                        .into_iter()
                        .map(|(c, v, s)| (Cell::Config(c), v, s)),
                ),
                K::Scheduled(_) => {
                    cells.push((Cell::Column(C::ProposalId), V::Unsigned(19), ""));
                    cells.push((Cell::Column(C::EffectiveEpoch), V::Unsigned(0), ""));
                    cells.extend(
                        config_expected(true)
                            .into_iter()
                            .map(|(c, v, s)| (Cell::NextConfig(c), v, s)),
                    );
                }
                K::Bucket(_) => {
                    for (c, n) in [
                        (C::RatioBps, u64::from(u32::MAX)),
                        (C::CliffEpochs, 0),
                        (C::LinearUnlockEpochs, 1),
                        (C::StartEpoch, u64::MAX),
                    ] {
                        cells.push((Cell::Column(c), V::Unsigned(n), ""))
                    }
                    for (c, n) in [(C::AllocatedAmount, 2u128), (C::ClaimedAmount, 3u128)] {
                        cells.push((Cell::Column(c), V::Unsigned128(n), ""))
                    }
                    for (c, s) in [(C::BucketId, " other bucket "), (C::Recipient, " Ω ")] {
                        cells.push((
                            Cell::Column(c),
                            V::Text {
                                utf8_bytes: s.len() as u64,
                            },
                            s,
                        ))
                    }
                }
                K::Issuance(_) => {
                    for (c, n) in [
                        (C::EpochIndex, 17),
                        (C::InflationRateBps, u64::from(u32::MAX)),
                    ] {
                        cells.push((Cell::Column(c), V::Unsigned(n), ""))
                    }
                    for (c, n) in [
                        (C::IssuedAmount, 0u128),
                        (C::StakingRewardAmount, 1u128),
                        (C::NodeServiceRewardAmount, 2u128),
                        (C::EcosystemPoolAmount, 3u128),
                        (C::SecurityReserveAmount, u128::from(u64::MAX)),
                    ] {
                        cells.push((Cell::Column(c), V::Unsigned128(n), ""))
                    }
                }
                K::Grant(id) => {
                    for (c, s) in [
                        (C::BeneficiaryAccountId, " other beneficiary "),
                        (C::IssuerId, "issuer"),
                        (C::IssuanceReason, "reason"),
                        (C::SpendScope, "scope"),
                        (C::SourceTreasuryBucketId, "treasury"),
                        (C::Status, if id == "none" { "issued" } else { "revoked" }),
                    ] {
                        cells.push((
                            Cell::Column(c),
                            V::Text {
                                utf8_bytes: s.len() as u64,
                            },
                            s,
                        ))
                    }
                    cells.push((
                        Cell::Column(C::IssuedAmount),
                        V::Unsigned128(u128::from(u64::MAX)),
                        "",
                    ));
                    for (c, n) in [(C::IssuedAtEpoch, 0), (C::ExpiresAtEpoch, 1)] {
                        cells.push((Cell::Column(c), V::Unsigned(n), ""))
                    }
                    cells.push((
                        Cell::Column(C::StatusUpdatedAtEpoch),
                        if id == "none" {
                            V::Unit
                        } else {
                            V::Unsigned(0)
                        },
                        "",
                    ));
                    cells.push((
                        Cell::Column(C::StatusReason),
                        if id == "none" {
                            V::Unit
                        } else {
                            V::Text { utf8_bytes: 0 }
                        },
                        "",
                    ));
                }
            }
            if !cfg!(feature = "test_tier_full") && cells.len() > 4 {
                let tail = cells.pop().unwrap();
                cells.truncate(3);
                cells.push(tail);
            }
            let memo_point = (!cfg!(feature = "test_tier_full")).then(|| {
                store
                    .state_session(physical(), MemoryClass::Recovery)
                    .unwrap()
                    .with_read_memo(256, 512 << 10)
                    .unwrap()
            });
            for (cell, expected, text) in cells {
                let mut output = Vec::new();
                let fresh_point;
                let point_state = match &memo_point {
                    Some(s) => s,
                    None => {
                        fresh_point = store
                            .state_session(physical(), MemoryClass::Recovery)
                            .unwrap();
                        &fresh_point
                    }
                };
                let before_state = point_state.remaining_io().unwrap();
                let point_values = store.value_session(physical());
                let mut point_io = logical();
                let mut point_keys = SemanticKeyBudget {
                    bytes_remaining: 1 << 20,
                };
                let mut point_context = ctx!(
                    context.root,
                    point_state,
                    &point_values,
                    &memory,
                    MemoryClass::Recovery,
                    &mut point_io,
                    &mut point_keys
                );
                assert_eq!(
                    read_qualified_main_token_policy_cell_v1(
                        MainTokenPolicyCellRequestV1 {
                            key,
                            cell,
                            qualification: &proof
                        },
                        &mut point_context,
                        128,
                        &mut output
                    )
                    .unwrap_or_else(|error| {
                        panic!("cold point {compression:?} {key:?} {cell:?}: {error:?}; state={:?}, values={:?}", point_state.remaining_io().unwrap(), point_values.remaining_io().unwrap())
                    }),
                    expected
                );
                assert_eq!(output, text.as_bytes());
                let remaining = point_state.remaining_io().unwrap();
                point_totals[0] += before_state.reads_remaining - remaining.reads_remaining;
                point_totals[1] +=
                    before_state.read_bytes_remaining - remaining.read_bytes_remaining;
                let remaining = point_values.remaining_io().unwrap();
                point_totals[2] += physical().reads_remaining - remaining.reads_remaining;
                point_totals[3] += physical().read_bytes_remaining - remaining.read_bytes_remaining;
            }
            eprintln!(
                "complete {compression:?} {key:?}: state={:?} values={:?}",
                state.remaining_io().unwrap(),
                values.remaining_io().unwrap()
            );
        }
        eprintln!(
            "independent public point totals {compression:?}: state_ops/bytes/value_ops/bytes={point_totals:?}; no single-session aggregate claim"
        );
    }
}

#[cfg(feature = "test_tier_full")]
#[path = "support/incremental_main_token_policy_operations.rs"]
mod operations;

#[cfg(feature = "test_tier_full")]
#[path = "support/incremental_main_token_policy_faults.rs"]
mod faults;

#[path = "support/incremental_main_token_policy_scaling.rs"]
mod scaling;

#[cfg(feature = "test_tier_full")]
#[path = "support/incremental_main_token_policy_pages.rs"]
mod pages;

#[cfg(feature = "test_tier_full")]
#[path = "support/incremental_main_token_policy_genesis.rs"]
mod genesis;

#[cfg(feature = "test_tier_full")]
#[path = "support/incremental_main_token_policy_malformed.rs"]
mod malformed;

#[cfg(feature = "test_tier_full")]
#[path = "support/incremental_main_token_policy_oracle.rs"]
mod oracle;

#[cfg(feature = "test_tier_full")]
#[path = "support/incremental_main_token_policy_status_output.rs"]
mod status_output;

#[cfg(feature = "test_tier_full")]
#[path = "support/incremental_main_token_policy_current_grant.rs"]
mod current_grant;

#[test]
fn point_and_receiver_skip_unchanged_symbol_across_value_chunks() {
    scaling::exercise_unchanged_symbol(&[
        64,
        2 * oasis7_formal_protocol::incremental_value::VALUE_CHUNK_BYTES + 17,
    ]);
}
