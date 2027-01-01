//! Host wrapper for `oasis7_chain_node_lifecycle::node_lifecycle` plus live
//! `FormalHttpServer`-coupled full-sync integration tests.

#[allow(unused_imports)]
pub(crate) use oasis7_chain_node_lifecycle::node_lifecycle::{
    LocalActionRecord, LocalInstance, LocalRuntimeArtifactV1, local_io, model, types,
};
#[cfg(unix)]
#[allow(unused_imports)]
pub(crate) use oasis7_chain_node_lifecycle::node_lifecycle::{
    actions, management, migration, operation_read, package, process, runtime_compatibility,
};

pub(crate) fn run<'a>(args: impl Iterator<Item = &'a str>) -> Result<(), String> {
    oasis7_chain_node_lifecycle::node_lifecycle::run_with_validator(args, |runtime_args| {
        crate::cli::parse_options(runtime_args.iter().map(String::as_str)).map(|_| ())
    })
}

#[cfg(all(test, unix))]
#[allow(unused_imports)]
pub(crate) use oasis7_chain_node_lifecycle::node_lifecycle::profile_report_tests;

#[cfg(test)]
#[path = "node_lifecycle/formal_full_sync.rs"]
pub(crate) mod formal_full_sync;

#[cfg(all(test, feature = "node-libp2p"))]
#[allow(unused_imports)]
pub(crate) use formal_full_sync::tests::read_gate_tests::network_fixture::{
    NetworkGates, network_gates, network_gates_for_count, network_gates_with_candidate_readers,
};

#[cfg(test)]
#[allow(unused_imports)]
pub(crate) use formal_full_sync::tests::read_gate_tests::startup_fixture::StartupV3Fixture;

#[cfg(all(test, unix))]
pub(crate) mod tests {
    use super::local_io as io;
    use std::path::{Path, PathBuf};

    #[test]
    fn local_node_export_existing_world_fixture() {
        use oasis7_runtime::{ChainResourceDerivationContext, Journal, Snapshot};
        let Some(destination) = std::env::var_os("OASIS7_NODE_EXISTING_WORLD_FIXTURE_OUT") else {
            return;
        };
        let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
        let genesis_path = manifest_dir
            .join(
                "../../doc/testing/evidence/public-testnet-governed-bootstrap-genesis-2026-06-06.json",
            )
            .canonicalize()
            .unwrap();
        let genesis: serde_json::Value = io::read(&genesis_path).unwrap();
        let world_id = genesis["world_id"].as_str().unwrap();
        let genesis_sha = io::sha256(&genesis_path).unwrap();
        let source = manifest_dir.join(
            "../../doc/testing/evidence/public-testnet-governed-bootstrap-world-2026-06-06/world",
        );
        let snapshot = Snapshot::load_json(source.join("snapshot.json")).unwrap();
        let journal = Journal::load_json(source.join("journal.json")).unwrap();
        let world = oasis7_runtime_world_host::world::from_snapshot(snapshot, journal).unwrap();
        let genesis_ref = format!("sha256:{genesis_sha}");
        let destination = PathBuf::from(destination);
        io::private_dir(&destination).unwrap();
        world
            .save_to_dir_with_chain_resource_context(
                &destination,
                ChainResourceDerivationContext {
                    world_id,
                    chain_id: world_id,
                    genesis_ref: Some(&genesis_ref),
                    created_at_height: 0,
                    manifest_height: 0,
                    commit_block_hash: None,
                    tick: world.state().time,
                },
                hex::encode([0x11u8; 32]),
                hex::encode([0x22u8; 32]),
            )
            .unwrap();
    }
}
