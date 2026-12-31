use super::*;
#[cfg(test)]
use oasis7_simulator::WorldEventKind;
use oasis7_simulator::{Action as SimulatorAction, ActionSubmitter};

impl NodeRuntimeExecutionDriver {
    pub(super) fn apply_simulator_actions(
        &mut self,
        context: &NodeExecutionCommitContext,
        simulator_actions: Vec<(SimulatorAction, ActionSubmitter)>,
    ) -> Result<
        (
            Option<ExecutionSimulatorMirrorRecord>,
            SimulatorMirrorCommitObservation,
        ),
        String,
    > {
        let height = context.height;
        if simulator_actions.is_empty() {
            return Ok((None, SimulatorMirrorCommitObservation::default()));
        }

        let action_count = simulator_actions.len();
        let mut rejected_action_count = 0_usize;
        for (action, submitter) in simulator_actions {
            submit_to_mirror(&mut self.simulator_mirror, action, submitter);
            let rejected = self.simulator_mirror.step_and_check_rejection().ok_or_else(|| {
                format!(
                    "execution driver simulator mirror step produced no event at height={height}"
                )
            })?;
            if rejected {
                rejected_action_count = rejected_action_count.saturating_add(1);
            }
        }

        let resource_commit_hash = execution_resource_commit_hash(&context.world_id, height);
        let resource_context = ChainResourceDerivationContext {
            world_id: context.world_id.as_str(),
            chain_id: context.world_id.as_str(),
            genesis_ref: None,
            created_at_height: 0,
            manifest_height: context.height,
            commit_block_hash: Some(resource_commit_hash.as_str()),
            tick: self.simulator_mirror.time(),
        };
        let snapshot_value = self
            .simulator_mirror
            .snapshot_with_chain_resource_context(resource_context);
        let journal_value = self.simulator_mirror.journal().archive();
        let snapshot_bytes = super::super::to_cbor(snapshot_value)?;
        let journal_bytes = super::super::to_cbor(journal_value)?;

        let snapshot_ref = self
            .execution_store
            .put_bytes(snapshot_bytes.as_slice())
            .map_err(|err| {
                format!(
                    "execution driver simulator CAS snapshot put failed: {:?}",
                    err
                )
            })?;
        let journal_ref = self
            .execution_store
            .put_bytes(journal_bytes.as_slice())
            .map_err(|err| {
                format!(
                    "execution driver simulator CAS journal put failed: {:?}",
                    err
                )
            })?;
        let state_root = blake3_hex(snapshot_bytes.as_slice());

        let observation = SimulatorMirrorCommitObservation {
            action_count,
            rejected_action_count,
            snapshot_bytes: snapshot_bytes.len(),
            journal_bytes: journal_bytes.len(),
        };

        Ok((
            Some(ExecutionSimulatorMirrorRecord {
                action_count,
                rejected_action_count,
                journal_len: self.simulator_mirror.journal().len(),
                snapshot_ref,
                journal_ref,
                state_root,
            }),
            observation,
        ))
    }
}

fn submit_to_mirror(mirror: &mut WorldKernel, action: SimulatorAction, submitter: ActionSubmitter) {
    match submitter {
        ActionSubmitter::System => mirror.submit_action_from_system(action),
        ActionSubmitter::Agent { agent_id } => mirror.submit_action_from_agent(agent_id, action),
        ActionSubmitter::Player { player_id } => {
            mirror.submit_action_from_player(player_id, action)
        }
    };
}

#[test]
fn simulator_mirror_receives_original_registration_storage() {
    fn assert_archive_bytes(mirror: &WorldKernel) {
        assert_eq!(
            super::super::to_cbor(mirror.journal().archive()).unwrap(),
            super::super::to_cbor(mirror.journal_snapshot()).unwrap()
        );
    }

    let mut mirror = WorldKernel::new();
    assert_archive_bytes(&mirror);
    let name = String::from("original location");
    let original = name.as_ptr();
    submit_to_mirror(
        &mut mirror,
        SimulatorAction::RegisterLocation {
            location_id: "site".into(),
            name,
            pos: oasis7_simulator::GeoPos::new(0, 0, 0),
            profile: oasis7_simulator::LocationProfile::default(),
        },
        ActionSubmitter::System,
    );
    let mut reference = mirror.clone();
    let event = reference.step().expect("registration event");
    assert_eq!(mirror.step_and_check_rejection(), Some(false));
    assert_archive_bytes(&mirror);
    assert_eq!(mirror.step_and_check_rejection(), None);
    assert_eq!(mirror.time(), reference.time());
    assert_eq!(mirror.journal(), reference.journal());
    let stored = mirror.journal().get(0).expect("journaled registration");
    assert_eq!(event, stored.to_owned());
    let WorldEventKind::LocationRegistered { name, .. } = stored.kind else {
        panic!("location registration expected");
    };
    assert_eq!(name, "original location");
    assert_eq!(name.as_ptr(), original);
    assert_eq!(mirror.journal().len(), 1);
    let duplicate = SimulatorAction::RegisterLocation {
        location_id: "site".into(),
        name: "duplicate".into(),
        pos: oasis7_simulator::GeoPos::new(0, 0, 0),
        profile: oasis7_simulator::LocationProfile::default(),
    };
    submit_to_mirror(&mut reference, duplicate.clone(), ActionSubmitter::System);
    submit_to_mirror(&mut mirror, duplicate, ActionSubmitter::System);
    assert!(matches!(
        reference.step().unwrap().kind,
        WorldEventKind::ActionRejected { .. }
    ));
    assert_eq!(mirror.step_and_check_rejection(), Some(true));
    assert_archive_bytes(&mirror);
    assert_eq!(mirror.state(), reference.state());
}
