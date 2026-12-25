use oasis7_node_types::NodeRole;

pub fn node_role_requires_execution_commit(role: NodeRole) -> bool {
    matches!(role, NodeRole::Sequencer)
}

pub fn node_role_materializes_execution_state(role: NodeRole) -> bool {
    matches!(
        role,
        NodeRole::Sequencer | NodeRole::Storage | NodeRole::Observer
    )
}
