//! Actual industrial delivery and original identity validation at the paid seam.
use super::*;
use crate::tests::capability_command_raw_publication_transaction_regressions::indexed_command_fixture;
use crate::world::paged_actions::tests::{bootstrap, limits, pages, parent, quota, work};
use oasis7_formal_protocol::incremental_execution::ExecutionTransaction;
use oasis7_proto::memory_budget::MemoryBudget;
const LONG: usize = 64 << 10;

fn fixture(manufactured: bool) -> (World, CapabilitySubject, ModuleManifest) {
    let (mut state, target) = crate::world_rules::tests::industrial_fixture::delivered();
    if manufactured {
        // This is a nonempty original public-key field, not a substitute owner
        // resolver. The original WorldState and Runtime validators decide it.
        state.starter_oc_claims.get_mut("owner").unwrap().public_key = Some("p".repeat(LONG));
    }
    let mut world = World::new_with_state(state);
    world
        .bind_cognition_runtime("control-world", "main", 0, None, "pending", 0)
        .unwrap();
    let owner = if manufactured {
        "player".into()
    } else {
        "o".repeat(LONG)
    };
    world
        .install_capability_agent_identity("owner", &owner, 1)
        .unwrap();
    let agent_id = if manufactured { target } else { "owner".into() };
    assert_eq!(world.state.is_manufactured_agent(&agent_id), manufactured);
    let identity = world
        .current_agent_identity(&agent_id)
        .expect("original industrial identity");
    let subject = CapabilitySubject::Agent {
        agent_id,
        owner_binding: identity.owner_binding,
        generation: identity.generation,
    };
    let (module_world, grant, _, _) = indexed_command_fixture(4, 4);
    let manifest = module_world
        .active_module_manifest(&grant.scope.module_id)
        .unwrap()
        .clone();
    crate::world::capability_authorization_events::validate_subject_for_manifest(
        &world, &subject, &manifest,
    )
    .unwrap();
    (world, subject, manifest)
}

#[test]
fn cold_subject_preserves_original_native_and_manufactured_identities_with_long_children() {
    for manufactured in [false, true] {
        let (world, subject, manifest) = fixture(manufactured);
        let memory = MemoryBudget::new(512 << 20, 0).unwrap();
        {
            let pages = pages(&memory);
            let owner = bootstrap(world, &pages);
            let mut io = quota();
            let mut ctx =
                ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
            let owner = owner
                .bootstrap_effects(&mut pages.clone(), &mut ctx)
                .map_err(|(_, error)| error)
                .unwrap();
            drop(ctx);
            let original = owner.state().world.snapshot();
            let address = std::ptr::from_ref(&*owner.state().world);
            let mut tx = ExecutionTransaction::begin(
                parent(owner.roots().clone()),
                [83; 32],
                &pages,
                &memory,
                limits(),
            )
            .unwrap();
            let mut io = quota();
            let mut ctx =
                ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
            let mut sink = pages.clone();
            let backend =
                IndexedCommandControl::new(&mut tx, &pages, &mut sink, &mut ctx, 8192, 2 << 20)
                    .unwrap();
            let mut ops = IndexedInputWork::new(&backend, 2 << 20, 2 << 20).unwrap();
            let baseline = memory.used();
            ops.subject(&owner.state().world, &subject, &manifest)
                .unwrap();
            assert_eq!(
                memory.used(),
                baseline,
                "temporary identity graphs have actually dropped"
            );
            assert_eq!(owner.state().world.snapshot(), original);
            assert_eq!(std::ptr::from_ref(&*owner.state().world), address);
            assert!(backend.take_failure().is_none());
        }
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn subject_admission_funds_real_long_identity_children_and_rejects_short_work_first() {
    for manufactured in [false, true] {
        let (world, subject, manifest) = fixture(manufactured);
        for short in [false, true] {
            let memory = MemoryBudget::new(4 << 20, 0).unwrap();
            let mut io = quota();
            let mut allowance = work();
            if short {
                allowance.bytes_remaining = (LONG / 2) as u64;
            }
            let mut ctx =
                ControlPageContext::new(&memory, &mut io, allowance, 1_000_000, || false).unwrap();
            let baseline = memory.used();
            let result = subject_admission(&world, &subject, &manifest, &mut ctx);
            if short {
                let error = result
                    .err()
                    .expect("long actual clone must be admitted before use");
                assert!(matches!(&error, PagedActionError::Page(_)), "{error:?}");
                assert!(format!("{error:?}").contains("ResourceLimited"));
                assert!(ctx.is_poisoned());
            } else {
                let phase = result.unwrap();
                assert!(memory.used() >= baseline + LONG);
                // Original code performs its real native/manufactured clones
                // while the phase remains owned, then drops them before fee.
                crate::world::capability_authorization_events::validate_subject_for_manifest(
                    &world, &subject, &manifest,
                )
                .unwrap();
                drop(phase);
                assert!(!ctx.is_poisoned());
            }
            assert_eq!(memory.used(), baseline);
            drop(ctx);
            assert_eq!(memory.used(), 0);
        }
    }
}
