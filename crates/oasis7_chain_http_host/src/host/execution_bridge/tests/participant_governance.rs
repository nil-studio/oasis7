use super::*;

pub(super) use oasis7_chain_node_ops::formal_live_survivor_participant_policy::install_for_identity;

pub(super) fn install(
    world: &mut RuntimeWorld,
    identity: &WorldIdentity,
    generation: u64,
    enabled: bool,
) {
    let mut current_namespace = namespace();
    current_namespace.instance_epoch = DecimalU64(generation);
    install_for_identity(world, identity, generation, enabled, current_namespace, 71);
}
