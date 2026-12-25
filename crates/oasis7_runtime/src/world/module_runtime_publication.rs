use oasis7_wasm_abi::{
    ModuleCallCaller, ModuleCallFailure, ModuleCallOrigin, ModuleCommandEnvelope,
    ModuleInvocationProvenance, ModuleOutput, ModuleSandbox,
};

use super::super::{WorldError, WorldEventBody};
use super::World;
use super::capability_authorization_command_stage::{PreparedTrustedCommand, TrustedCommandStage};

impl World {
    pub fn execute_module_call(
        &mut self,
        module_id: &str,
        trace_id: impl Into<String>,
        input: Vec<u8>,
        sandbox: &mut dyn ModuleSandbox,
    ) -> Result<ModuleOutput, WorldError> {
        let (resolved_module_id, state_key, manifest) = {
            let target = self.resolve_legacy_module_command_target(module_id)?;
            (
                target.module_id.to_owned(),
                target.state_key.to_owned(),
                target.manifest.clone(),
            )
        };
        self.execute_resolved_module_call(
            &resolved_module_id,
            &state_key,
            &manifest,
            trace_id,
            input,
            sandbox,
        )
    }

    pub fn execute_module_instance_call(
        &mut self,
        instance_id: &str,
        trace_id: impl Into<String>,
        input: Vec<u8>,
        sandbox: &mut dyn ModuleSandbox,
    ) -> Result<ModuleOutput, WorldError> {
        let (resolved_module_id, state_key, manifest) = {
            let target = self.resolve_explicit_module_instance_target(instance_id)?;
            (
                target.module_id.to_owned(),
                target.state_key.to_owned(),
                target.manifest.clone(),
            )
        };
        self.execute_resolved_module_call(
            &resolved_module_id,
            &state_key,
            &manifest,
            trace_id,
            input,
            sandbox,
        )
    }

    fn execute_resolved_module_call(
        &mut self,
        module_id: &str,
        state_key: &str,
        manifest: &oasis7_wasm_abi::ModuleManifest,
        trace_id: impl Into<String>,
        input: Vec<u8>,
        sandbox: &mut dyn ModuleSandbox,
    ) -> Result<ModuleOutput, WorldError> {
        let mut staged = TrustedCommandStage::new(self)?;
        let result = staged.execute_module_call_with_manifest_and_state_key(
            module_id,
            state_key,
            manifest,
            trace_id.into(),
            input,
            sandbox,
        );
        let prepared = match result {
            Ok(output) => {
                let state_root = staged.consensus_state_root_hash()?;
                Ok((staged.prepare(state_root)?, output))
            }
            Err(error) => {
                drop(staged);
                Err(error)
            }
        };
        self.publish_prepared_module_output(prepared)
    }

    /// Execute a declared module command through the existing metered call path.
    ///
    /// Command admission is completed before the sandbox is touched, then the
    /// complete call is staged so only a successful result publishes mutation.
    pub fn execute_module_command(
        &mut self,
        module_id: &str,
        trace_id: impl Into<String>,
        envelope: ModuleCommandEnvelope,
        sandbox: &mut dyn ModuleSandbox,
    ) -> Result<ModuleOutput, WorldError> {
        self.execute_module_command_with_provenance(
            module_id,
            trace_id,
            envelope,
            ModuleInvocationProvenance {
                caller: ModuleCallCaller::LegacyUnspecified,
                origin: ModuleCallOrigin {
                    kind: "legacy_unspecified".to_string(),
                    id: "legacy_unspecified".to_string(),
                },
            },
            sandbox,
        )
    }

    /// Execute a declared module command against an explicit active `instance_id`
    /// without global `module_id` fallback.
    pub fn execute_module_instance_command(
        &mut self,
        instance_id: &str,
        trace_id: impl Into<String>,
        envelope: ModuleCommandEnvelope,
        sandbox: &mut dyn ModuleSandbox,
    ) -> Result<ModuleOutput, WorldError> {
        self.execute_module_instance_command_with_provenance(
            instance_id,
            trace_id,
            envelope,
            ModuleInvocationProvenance {
                caller: ModuleCallCaller::LegacyUnspecified,
                origin: ModuleCallOrigin {
                    kind: "legacy_unspecified".to_string(),
                    id: "legacy_unspecified".to_string(),
                },
            },
            sandbox,
        )
    }

    /// Execute a module command while keeping trusted provenance outside the
    /// untrusted command envelope and publishing the resulting world atomically.
    pub fn execute_module_command_with_provenance(
        &mut self,
        module_id: &str,
        trace_id: impl Into<String>,
        envelope: ModuleCommandEnvelope,
        provenance: ModuleInvocationProvenance,
        sandbox: &mut dyn ModuleSandbox,
    ) -> Result<ModuleOutput, WorldError> {
        let prepared = {
            let target = self.resolve_legacy_module_command_target(module_id)?;
            let mut staged = TrustedCommandStage::new(self)?;
            let result = self.execute_module_command_for_target_inner(
                &mut staged,
                target,
                trace_id,
                envelope,
                provenance,
                sandbox,
            );
            match result {
                Ok(output) => {
                    let state_root = staged.consensus_state_root_hash()?;
                    Ok((staged.prepare(state_root)?, output))
                }
                Err(error) => {
                    drop(staged);
                    Err(error)
                }
            }
        };
        self.publish_prepared_module_output(prepared)
    }

    /// Execute a module command against an explicit active `instance_id` while
    /// keeping trusted provenance outside the untrusted command envelope.
    pub fn execute_module_instance_command_with_provenance(
        &mut self,
        instance_id: &str,
        trace_id: impl Into<String>,
        envelope: ModuleCommandEnvelope,
        provenance: ModuleInvocationProvenance,
        sandbox: &mut dyn ModuleSandbox,
    ) -> Result<ModuleOutput, WorldError> {
        let prepared = {
            let target = self.resolve_explicit_module_instance_target(instance_id)?;
            let mut staged = TrustedCommandStage::new(self)?;
            let result = self.execute_module_command_for_target_inner(
                &mut staged,
                target,
                trace_id,
                envelope,
                provenance,
                sandbox,
            );
            match result {
                Ok(output) => {
                    let state_root = staged.consensus_state_root_hash()?;
                    Ok((staged.prepare(state_root)?, output))
                }
                Err(error) => {
                    drop(staged);
                    Err(error)
                }
            }
        };
        self.publish_prepared_module_output(prepared)
    }

    fn publish_prepared_module_output(
        &mut self,
        prepared: Result<(PreparedTrustedCommand, ModuleOutput), WorldError>,
    ) -> Result<ModuleOutput, WorldError> {
        match prepared {
            Ok((prepared, output)) => {
                if self.take_fail_next_append_after_publication_prepare_for_test() {
                    return Err(WorldError::ResourceBalanceInvalid {
                        reason: "injected append_event failure after publication preparation"
                            .to_string(),
                    });
                }
                prepared.install(self)?;
                Ok(output)
            }
            Err(error @ WorldError::ModuleCallFailed { .. }) => {
                let WorldError::ModuleCallFailed {
                    module_id,
                    trace_id,
                    code,
                    detail,
                } = &error
                else {
                    unreachable!("error pattern checked above")
                };
                self.append_event(
                    WorldEventBody::ModuleCallFailed(ModuleCallFailure {
                        module_id: module_id.clone(),
                        trace_id: trace_id.clone(),
                        code: code.clone(),
                        detail: detail.clone(),
                    }),
                    None,
                )?;
                Err(error)
            }
            Err(error) => Err(error),
        }
    }
}
