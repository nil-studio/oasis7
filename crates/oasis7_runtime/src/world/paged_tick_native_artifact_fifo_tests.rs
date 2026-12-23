use super::*;
use crate::{ModuleSourcePackage, ReleaseSecurityPolicy};
use oasis7_agent_api::module_source::{ModuleSourceCompileError as Error, ModuleSourceCompiler};
use std::sync::Arc;

const CONTENT: &[u8] = b"\0asm\x01\0\0\0";
fn key() -> String {
    crate::util::sha256_hex(CONTENT)
}
fn binary(actor: &str) -> Action {
    Action::DeployModuleArtifact {
        publisher_agent_id: actor.into(),
        wasm_hash: key(),
        wasm_bytes: CONTENT.to_vec(),
    }
}
fn source() -> Action {
    Action::CompileModuleArtifactFromSource {
        publisher_agent_id: "seller".into(),
        module_id: "fifo.module".into(),
        source_package: ModuleSourcePackage {
            manifest_path: "Cargo.toml".into(),
            files: std::collections::BTreeMap::from([("Cargo.toml".into(), vec![42; 2048])]),
        },
    }
}
struct Compiler;
impl ModuleSourceCompiler for Compiler {
    fn compile(&self, _: &str, _: &ModuleSourcePackage) -> Result<Vec<u8>, Error> {
        Ok(CONTENT.to_vec())
    }
    fn compile_to(
        &self,
        module: &str,
        package: &ModuleSourcePackage,
        maximum: usize,
        writer: &mut dyn std::io::Write,
        progress: &mut dyn FnMut(u64, u64) -> Result<(), Error>,
    ) -> Result<(), Error> {
        assert_eq!(module, "fifo.module");
        assert_eq!(package.files["Cargo.toml"].len(), 2048);
        assert!(maximum >= CONTENT.len());
        for chunk in CONTENT.chunks(3) {
            progress(1, chunk.len() as u64)?;
            writer.write_all(chunk)?;
        }
        Ok(())
    }
}
fn price() -> Action {
    Action::ListModuleArtifactForSale {
        seller_agent_id: "seller".into(),
        wasm_hash: key(),
        price_kind: ResourceKind::Data,
        price_amount: 8,
    }
}
#[test]
fn compiled_content_and_binary_use_one_deployment_and_reset_open_market() {
    let mut w = fixture_market();
    w.set_module_source_compiler(Arc::new(Compiler));
    for action in [
        source(),
        price(),
        Action::PlaceModuleArtifactBid {
            bidder_agent_id: "buyer".into(),
            wasm_hash: key(),
            price_kind: ResourceKind::Data,
            price_amount: 4,
        },
    ] {
        w.submit_action(action);
    }
    let last = w.submit_action(binary("other"));
    compare(w, last, |prefix, events| {
        let state = &prefix.state;
        assert_eq!(state.module_artifact_owners[&key()], "other");
        assert!(!state.module_artifact_listings.contains_key(&key()));
        assert!(!state.module_artifact_bids.contains_key(&key()));
        assert_eq!(
            state.agents["seller"]
                .state
                .resources
                .get(ResourceKind::Data),
            99
        );
        assert_eq!(
            state.agents["seller"]
                .state
                .resources
                .get(ResourceKind::Electricity),
            97
        );
        assert_eq!(
            state.agents["other"]
                .state
                .resources
                .get(ResourceKind::Electricity),
            99
        );
        assert_eq!(
            events
                .iter()
                .filter(|e| matches!(
                    e.body,
                    WorldEventBody::Domain(DomainEvent::ModuleArtifactDeployed { .. })
                ))
                .count(),
            2
        );
    });
}
#[test]
fn streamed_bytes_remain_readable_after_the_fee_and_same_tick_sale() {
    let mut w = fixture_market();
    w.set_module_source_compiler(Arc::new(Compiler));
    w.submit_action(source());
    w.submit_action(price());
    let last = w.submit_action(Action::BuyModuleArtifact {
        buyer_agent_id: "buyer".into(),
        wasm_hash: key(),
    });
    compare(w.clone(), last, |prefix, _| {
        assert_eq!(prefix.state.module_artifact_owners[&key()], "buyer")
    });
    with_phase(w, no_stop, |phase, worker| {
        let drained = phase
            .drain_native_fifo(worker, MAX)
            .unwrap_or_else(|_| panic!("compile and sell"));
        let frame = &drained.frame;
        frame
            .contribute(|ctx| {
                let view = frame.modules.view();
                assert_eq!(view.artifact(&key(), ctx)?, Some(CONTENT));
                assert!(view.has_module_artifact(&key(), ctx)?);
                assert_eq!(view.artifact_owner(&key(), ctx)?, Some("buyer"));
                Ok(())
            })
            .unwrap();
    });
}
#[test]
fn denied_deployments_preserve_fee_stock_and_content() {
    let base_world = fixture_market();
    for production in [false, true] {
        let mut w = base_world.clone();
        if production {
            w.set_release_security_policy(ReleaseSecurityPolicy::production_hardened());
            w.set_module_source_compiler(Arc::new(Compiler));
        }
        w.set_agent_resource_balance("seller", ResourceKind::Electricity, 0)
            .unwrap();
        w.submit_action(source());
        w.submit_action(binary("absent"));
        w.submit_action(Action::DeployModuleArtifact {
            publisher_agent_id: "other".into(),
            wasm_hash: "wrong".into(),
            wasm_bytes: CONTENT.to_vec(),
        });
        let last = w.submit_action(binary("seller"));
        compare(w, last, |prefix, events| {
            assert!(!prefix.state.module_artifact_owners.contains_key(&key()));
            assert_eq!(
                events
                    .iter()
                    .filter(|e| matches!(
                        e.body,
                        WorldEventBody::Domain(DomainEvent::ActionRejected { .. })
                    ))
                    .count(),
                4
            );
        });
    }
}
struct Broken;
impl ModuleSourceCompiler for Broken {
    fn compile(&self, _: &str, _: &ModuleSourcePackage) -> Result<Vec<u8>, Error> {
        panic!("legacy compiler call")
    }
    fn compile_to(
        &self,
        _: &str,
        _: &ModuleSourcePackage,
        maximum: usize,
        writer: &mut dyn std::io::Write,
        _: &mut dyn FnMut(u64, u64) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let chunk = [0u8; 4096];
        for _ in 0..=maximum / chunk.len() {
            if writer.write_all(&chunk).is_err() {
                break;
            }
        }
        Ok(())
    }
}
#[test]
fn ignored_stream_failure_discards_the_earlier_paid_deployment() {
    let mut w = fixture_market();
    w.set_module_source_compiler(Arc::new(Broken));
    w.submit_action(binary("buyer"));
    w.submit_action(source());
    with_phase(w, no_stop, |phase, worker| {
        assert!(phase.drain_native_fifo(worker, MAX).is_err())
    });
}
struct OversizedError;
impl ModuleSourceCompiler for OversizedError {
    fn compile(&self, _: &str, _: &ModuleSourcePackage) -> Result<Vec<u8>, Error> {
        panic!("unmetered call")
    }
    fn compile_to(
        &self,
        _: &str,
        _: &ModuleSourcePackage,
        _: usize,
        _: &mut dyn std::io::Write,
        _: &mut dyn FnMut(u64, u64) -> Result<(), Error>,
    ) -> Result<(), Error> {
        Err(Error::Io(String::with_capacity(65537)))
    }
}
#[test]
fn compiler_error_capacity_cannot_escape_diagnostic_reservation() {
    let mut w = fixture_market();
    w.set_module_source_compiler(Arc::new(OversizedError));
    w.submit_action(source());
    with_phase(w, no_stop, |phase, worker| {
        assert!(phase.drain_native_fifo(worker, MAX).is_err())
    });
}
