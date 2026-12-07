//! Original JSON hashes of the two concrete invocation manifest sources.
use crate::world::paged_actions::PagedActionError;
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation, ReservedValue};
use oasis7_wasm_abi::ModuleManifest;
use oasis7_world_state::{
    control_page_cbor::ControlPageContext,
    manifest::Manifest,
    util::{JsonHashWorkErrorV1, hash_json_with_work_v1},
};
use std::mem::size_of;

#[derive(Clone, Copy)]
pub(in crate::world) enum ManifestHashSource<'a> {
    World(&'a Manifest),
    Module(&'a ModuleManifest),
}

/// Keep the original codec verdict for its original Business/VM mapping.
/// This is not a WorldError conversion or a context-fatal return.
pub(in crate::world) struct PaidManifestHashCodec {
    error: serde_json::Error,
    _phase: MemoryReservation,
}
impl PaidManifestHashCodec {
    pub(in crate::world) fn error(&self) -> &serde_json::Error {
        &self.error
    }
}
pub(in crate::world) enum ManifestHashOutcome {
    Hash(ReservedValue<String>),
    Codec(PaidManifestHashCodec),
}

// Pinned serde_json ErrorImpl holds ErrorCode and two usize coordinates.
// ErrorCode's largest payload is Box<str> or io::Error plus a discriminant.
// These concrete derived manifest graphs have no custom-message serializer:
// the actual allocating failure is the callback's simple IO wrapper. Its Box
// must be funded even though the original typed work cause subsequently wins.
fn error_phase_bytes() -> usize {
    size_of::<Box<str>>().max(size_of::<std::io::Error>())
        + 3 * size_of::<usize>()
        + size_of::<serde_json::Error>()
}

pub(in crate::world) fn hash_manifest<C: FnMut() -> bool>(
    source: ManifestHashSource<'_>,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<ManifestHashOutcome, PagedActionError> {
    ctx.contribute(|ctx| {
        // Visit concrete physical fields before the JSON serializer can scan
        // any variable-length text. The real source owner remains borrowed.
        match source {
            ManifestHashSource::World(value) => {
                ctx.visit_tick_world_manifest_hash_source(value, 0)?
            }
            ManifestHashSource::Module(value) => {
                ctx.visit_tick_module_manifest_hash_source(value, 0)?
            }
        }
        let output = ctx
            .memory_budget()
            .reserve(size_of::<String>() + 64, MemoryClass::Ordinary)?;
        let phase = ctx
            .memory_budget()
            .reserve(error_phase_bytes(), MemoryClass::Ordinary)?;
        let mut work = |visits, bytes| ctx.charge_work(visits, bytes);
        let result = match source {
            ManifestHashSource::World(value) => hash_json_with_work_v1(value, &mut work),
            ManifestHashSource::Module(value) => hash_json_with_work_v1(value, &mut work),
        };
        match result {
            Ok(value) => {
                drop(phase);
                Ok(ManifestHashOutcome::Hash(output.retain(value)))
            }
            Err(JsonHashWorkErrorV1::Work(error)) => Err(error.into()),
            Err(JsonHashWorkErrorV1::Codec(error)) => {
                drop(output);
                Ok(ManifestHashOutcome::Codec(PaidManifestHashCodec {
                    error,
                    _phase: phase,
                }))
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::capability_authorization_command_stage::{
        ModuleBusinessFailureView, ModuleVmFailureView,
    };
    use crate::world::paged_actions::tests::{quota, work};
    use oasis7_proto::memory_budget::MemoryBudget;

    #[test]
    fn concrete_hashes_match_original_json_and_keep_output_fee_after_context_drop() {
        let world = Manifest {
            version: 7,
            content: serde_json::json!({"escaped":"原始\n\"", "large":"q".repeat(8193)}),
        };
        let module = ModuleManifest {
            module_id: "module".into(),
            name: "Module".into(),
            version: "1".into(),
            kind: oasis7_wasm_abi::ModuleKind::Pure,
            role: oasis7_wasm_abi::ModuleRole::Rule,
            wasm_hash: "hash".into(),
            interface_version: "wasm-1".into(),
            exports: vec!["run".into()],
            subscriptions: vec![],
            required_caps: vec!["read".into()],
            abi_contract: oasis7_wasm_abi::ModuleAbiContract::default(),
            artifact_identity: None,
            limits: oasis7_wasm_abi::ModuleLimits::default(),
        };
        for source in [
            ManifestHashSource::World(&world),
            ManifestHashSource::Module(&module),
        ] {
            let memory = MemoryBudget::new(1 << 20, 0).unwrap();
            let mut io = quota();
            let mut ctx =
                ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
            let expected = match source {
                ManifestHashSource::World(value) => {
                    oasis7_world_state::util::hash_json(value).unwrap()
                }
                ManifestHashSource::Module(value) => {
                    oasis7_world_state::util::hash_json(value).unwrap()
                }
            };
            let ManifestHashOutcome::Hash(hash) = hash_manifest(source, &mut ctx).unwrap() else {
                panic!("concrete manifest codec failure")
            };
            assert_eq!(hash.as_str(), expected);
            assert!(!ctx.is_poisoned());
            drop(ctx);
            assert_eq!(memory.used(), size_of::<String>() + 64);
            drop(hash);
            assert_eq!(memory.used(), 0);
        }
    }

    #[test]
    fn hash_output_and_error_phase_are_both_admitted_before_serialization() {
        let source = Manifest::default();
        let n = size_of::<String>() + 64 + error_phase_bytes();
        for allowance in [0, n - 1, n] {
            let memory = MemoryBudget::new(1024 + allowance, 0).unwrap();
            let mut io = quota();
            let mut ctx =
                ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
            let result = hash_manifest(ManifestHashSource::World(&source), &mut ctx);
            assert_eq!(result.is_ok(), allowance == n);
            assert_eq!(ctx.is_poisoned(), allowance < n);
            drop(result);
            drop(ctx);
            assert_eq!(memory.used(), 0);
        }
    }

    #[test]
    fn json_writer_work_failure_keeps_typed_cause_and_releases_the_error_phase() {
        let source = Manifest {
            version: 1,
            content: serde_json::Value::Null,
        };
        let n = size_of::<String>() + 64 + error_phase_bytes();
        let memory = MemoryBudget::new(1 << 20, 0).unwrap();
        let mut io = quota();
        let mut no_output_bytes = work();
        no_output_bytes.bytes_remaining = 0;
        let phase_seen = std::cell::Cell::new(false);
        let baseline = std::cell::Cell::new(0);
        let mut ctx = ControlPageContext::new(&memory, &mut io, no_output_bytes, 100_000, || {
            // Observe actual admission, not a brittle callback invocation count.
            if baseline.get() != 0 && memory.used() == baseline.get() + n {
                phase_seen.set(true);
            }
            false
        })
        .unwrap();
        // The context also funds this capturing cancellation closure.
        baseline.set(memory.used());
        let error = hash_manifest(ManifestHashSource::World(&source), &mut ctx)
            .err()
            .expect("JSON writer succeeded without byte work");
        assert!(
            phase_seen.get(),
            "failure occurred before the hash/error phase"
        );
        assert!(matches!(
            error,
            PagedActionError::Page(
                oasis7_world_state::control_page_cbor::ControlPageError::Value(
                    oasis7_formal_protocol::incremental_value::ValueTreeError::ResourceLimited(
                        "control consumer bytes"
                    )
                )
            )
        ));
        assert!(ctx.is_poisoned());
        assert_eq!(memory.used(), baseline.get());
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }

    #[test]
    fn retained_codec_mapping_preserves_original_serde_string_and_vm_text() {
        use super::super::module_failure::{construct_hash_business_error, construct_vm_failure};
        let memory = MemoryBudget::new(1 << 20, 0).unwrap();
        let mut io = quota();
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
        // The defensive codec branch is exercised with the same simple IO
        // ErrorImpl the concrete hash writer can allocate on a work failure.
        let phase = memory
            .reserve(error_phase_bytes(), MemoryClass::Ordinary)
            .unwrap();
        let codec = PaidManifestHashCodec {
            error: serde_json::Error::io(std::io::ErrorKind::Other.into()),
            _phase: phase,
        };
        let expected: crate::WorldError =
            serde_json::Error::io(std::io::ErrorKind::Other.into()).into();
        let business = construct_hash_business_error(&codec, &mut ctx).unwrap();
        assert_eq!(
            format!("{:?}", business.world_error()),
            format!("{expected:?}")
        );
        business.admit_debug(&mut ctx).unwrap();
        let verdict = construct_vm_failure(
            "module",
            "trace",
            oasis7_wasm_abi::ModuleCallErrorCode::PolicyDenied,
            format_args!(
                "pure policy hook {} cannot read world config hash: {:?}",
                "policy",
                business.world_error()
            ),
            &mut ctx,
        )
        .unwrap();
        assert_eq!(
            verdict.failure().detail,
            format!("pure policy hook policy cannot read world config hash: {expected:?}")
        );
        assert!(!ctx.is_poisoned());
        drop(codec);
        drop(business);
        drop(ctx);
        assert!(memory.used() > 0);
        drop(verdict);
        assert_eq!(memory.used(), 0);
    }

    #[test]
    fn serde_business_string_zero_n_minus_one_n_is_admitted_before_display_copy() {
        use super::super::module_failure::construct_hash_business_error;
        let text = serde_json::Error::io(std::io::ErrorKind::Other.into()).to_string();
        let n = size_of::<crate::WorldError>() + text.len();
        for allowance in [0, n - 1, n] {
            let memory = MemoryBudget::new(1024 + error_phase_bytes() + allowance, 0).unwrap();
            let mut io = quota();
            let mut ctx =
                ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
            let phase = memory
                .reserve(error_phase_bytes(), MemoryClass::Ordinary)
                .unwrap();
            let codec = PaidManifestHashCodec {
                error: serde_json::Error::io(std::io::ErrorKind::Other.into()),
                _phase: phase,
            };
            let result = construct_hash_business_error(&codec, &mut ctx);
            assert_eq!(result.is_ok(), allowance == n);
            assert_eq!(ctx.is_poisoned(), allowance < n);
            drop(result);
            drop(codec);
            drop(ctx);
            assert_eq!(memory.used(), 0);
        }
    }
}
