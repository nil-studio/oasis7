#![cfg(all(unix, not(target_arch = "wasm32")))]

#[path = "../support/incremental_runtime_scheduler_fixture.rs"]
mod scheduler_fixture;
use scheduler_fixture::*;

#[test]
fn scheduler_controls_root_only_cold_original_values() {
    scheduler_controls_root_only_cold_original_values_case(PageCompression::Raw);
}
#[cfg(feature = "test_tier_full")]
#[test]
fn scheduler_controls_root_only_cold_original_values_zstd() {
    scheduler_controls_root_only_cold_original_values_case(PageCompression::Zstd);
}
fn scheduler_controls_root_only_cold_original_values_case(compression: PageCompression) {
    {
        let directory = Directory::new();
        let path = directory.0.join("pages");
        let canonical = {
            let memory = MemoryBudget::new(64 << 20, 8 << 20).unwrap();
            let store = IncrementalPageStore::create(&path, memory.clone(), compression).unwrap();
            seed(&store, &memory).canonical_bytes().unwrap()
        };
        let memory = MemoryBudget::new(8 << 20, 4 << 20).unwrap();
        let _caller = memory.reserve(128 << 10, MemoryClass::Recovery).unwrap();
        let store =
            IncrementalPageStore::open(&path, memory.clone(), compression, MemoryClass::Recovery)
                .unwrap();
        let roots = RootSetV1::from_canonical_bytes(&canonical).unwrap();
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
        let mut ctx = read_ctx!(
            roots
                .state
                .iter()
                .find(|r| r.namespace == StateNamespaceV1::Scheduler)
                .unwrap(),
            &state,
            &values,
            &memory,
            MemoryClass::Recovery,
            &mut io,
            &mut keys
        );
        let family = qualify_runtime_scheduler_controls_v1(
            &roots,
            &mut ctx,
            &mut scan(),
            &mut scan(),
            &mut 1000,
            32,
        )
        .unwrap();
        family.validate_binding(&roots.digest().unwrap()).unwrap();
        assert!(family.validate_binding(&[0; 32]).is_err());
        use RuntimeSchedulerControlValueV1 as V;
        use RuntimeSchedulerScalarV1 as S;
        // Independent original column/value oracle, including empty Some cursor.
        for (field, want) in [
            (S::Cursor, V::Text { utf8_bytes: 0 }),
            (S::MaxPendingActions, V::Unsigned(usize::MAX as u64)),
            (S::MaxPendingEffects, V::Unsigned(0)),
            (S::MaxInflightEffects, V::Unsigned(17)),
            (S::PendingActionsEvicted, V::Unsigned(u64::MAX)),
            (S::PendingEffectsEvicted, V::Unsigned(0)),
            (S::InflightEffectsEvicted, V::Unsigned(19)),
        ] {
            assert_eq!(
                read_qualified_runtime_scheduler_scalar_v1(
                    field,
                    &roots,
                    &family,
                    &mut ctx,
                    32,
                    &mut std::io::sink()
                )
                .unwrap(),
                want
            );
        }
        let routing = open_qualified_runtime_routing_v1(&roots, &family, &mut ctx).unwrap();
        assert_eq!(routing.root().leaf_count, 8);
        use RuntimeRoutingColumnV1 as C;
        for (column, want) in [
            (C::LastDueCount, usize::MAX as u64),
            (C::LastInvokedCount, 0),
            (C::LastMissingInvocationCount, 23),
            (C::MissingInvocationCount, u64::MAX),
            (C::OldestOverdueTicks, 0),
            (C::RoutingCount, 29),
        ] {
            assert_eq!(
                read_qualified_runtime_routing_column_v1(column, &roots, &family, &mut ctx)
                    .unwrap(),
                V::Unsigned(want)
            );
        }
    }
}

#[path = "../support/incremental_runtime_scheduler_operations.rs"]
mod operations;

#[path = "../support/incremental_runtime_scheduler_schema.rs"]
mod schema;

#[cfg(feature = "test_tier_full")]
#[path = "../support/incremental_runtime_scheduler_pages.rs"]
mod pages;

#[path = "../support/incremental_runtime_scheduler_faults.rs"]
mod faults;

#[path = "../support/incremental_runtime_scheduler_literal.rs"]
mod literal;

#[path = "../support/incremental_runtime_scheduler_genesis.rs"]
mod genesis;

#[path = "../support/incremental_runtime_scheduler_class.rs"]
mod class;
