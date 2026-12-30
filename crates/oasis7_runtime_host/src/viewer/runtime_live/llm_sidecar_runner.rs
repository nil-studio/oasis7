use super::*;

enum RegistrationSource<'a> {
    Offline(&'a RuntimeWorld),
    Projected,
}

// The observation mapper replaces the seed's agents with the Runtime roster
// but preserves its long-term memories. Registration needs no other projection.
struct RunnerRoster<'a> {
    ids: Vec<String>,
    memory_model: Option<&'a WorldModel>,
    phase4_mode: oasis7_agent_api::phase4_playability_escort::Phase4PlayabilityRuleModeV1,
    world_state: Option<&'a crate::runtime::WorldState>,
}

impl<'a> RunnerRoster<'a> {
    fn offline(world: &'a RuntimeWorld, seed: Option<&'a WorldModel>) -> Self {
        Self {
            ids: world.state().agents.keys().cloned().collect(),
            memory_model: seed,
            phase4_mode: world.phase4_playability_rule_mode(),
            world_state: Some(world.state()),
        }
    }

    fn projected(facts: &'a AgentObservationView) -> Self {
        Self {
            ids: facts.roster.agents.keys().cloned().collect(),
            memory_model: facts.seed.as_deref(),
            phase4_mode: Default::default(),
            world_state: None,
        }
    }

    fn memory(&self, agent_id: &str) -> &'a [oasis7_simulator::LongTermMemoryEntry] {
        self.memory_model
            .and_then(|model| model.agent_long_term_memories.get(agent_id))
            .map(Vec::as_slice)
            .unwrap_or_default()
    }
}

impl RuntimeLlmSidecar {
    /// Lazily admit the Hosted local-mock provider context for prompt control
    /// after the authoritative chain world has arrived. A headed client may
    /// submit Apply before auto-play ever asks the decision loop to initialize
    /// its runner; this uses the same Runtime-owned preparation as that path.
    pub(in crate::viewer::runtime_live) fn prepare_hosted_local_mock_prompt_context(
        &mut self,
        world: &mut RuntimeWorld,
        config: &WorldConfig,
        world_id: &str,
    ) -> Result<(), String> {
        if !self.hosted_local_mock_test_lane {
            return Ok(());
        }
        self.refresh_observation_view(world, config)?;
        self.ensure_runner_initialized()?;
        let facts = self
            .observation_view
            .take()
            .ok_or_else(|| "Hosted local-mock provider observation view missing".to_string())?;
        self.prepare_provider_request_contexts(world, &facts, world_id)
    }

    #[cfg(test)]
    pub(in crate::viewer::runtime_live) fn replace_builtin_runner_for_test(
        &mut self,
        runner: AsyncAgentRunner,
    ) {
        self.runner = Some(RuntimeDecisionRunner::Builtin(runner));
    }

    #[cfg(test)]
    pub(in crate::viewer::runtime_live) fn replace_provider_backed_runner_for_test(
        &mut self,
        agent_id: &str,
    ) -> Result<(), String> {
        let behavior = ProviderBackedAgentBehavior::new(
            agent_id.to_string(),
            crate::simulator::MockDecisionProvider::new("hosted-local-mock-runtime-test-provider"),
            vec![ActionCatalogEntry::new("wait", "wait")],
        );
        let mut runner = AsyncAgentRunner::with_default_capacity();
        runner
            .register(behavior)
            .map_err(|error| format!("register ProviderBacked test actor: {error:?}"))?;
        self.runner = Some(RuntimeDecisionRunner::ProviderBacked(runner));
        self.provider_agent_ids.insert(agent_id.to_string());
        Ok(())
    }

    #[cfg(test)]
    pub(in crate::viewer::runtime_live) fn prepare_provider_backed_test_context(
        &mut self,
        world: &mut RuntimeWorld,
        config: &WorldConfig,
        world_id: &str,
        agent_id: &str,
    ) -> Result<(), String> {
        self.replace_provider_backed_runner_for_test(agent_id)?;
        self.provider_contexts.clear();
        self.refresh_observation_view(world, config)?;
        let facts = self
            .observation_view
            .take()
            .ok_or_else(|| "Hosted local-mock provider observation view missing".to_string())?;
        self.prepare_provider_request_contexts(world, &facts, world_id)
    }

    #[cfg(test)]
    pub(in crate::viewer::runtime_live) fn refresh_provider_backed_test_context(
        &mut self,
        world: &mut RuntimeWorld,
        config: &WorldConfig,
        world_id: &str,
    ) -> Result<(), String> {
        self.refresh_observation_view(world, config)?;
        let facts = self
            .observation_view
            .take()
            .ok_or_else(|| "Hosted local-mock provider observation view missing".to_string())?;
        self.prepare_provider_request_contexts(world, &facts, world_id)
    }

    #[cfg(test)]
    pub(in crate::viewer::runtime_live) fn provider_test_goal_summary(
        &self,
        agent_id: &str,
    ) -> Option<String> {
        self.provider_contexts.get(agent_id).map(|context| {
            context
                .turn_context
                .goal_snapshot
                .short_term_summary
                .clone()
        })
    }

    #[cfg(test)]
    pub(in crate::viewer::runtime_live) fn provider_test_context_binding(
        &self,
        agent_id: &str,
    ) -> Option<RuntimeBindingV1> {
        self.provider_contexts
            .get(agent_id)
            .map(|context| context.request_context.runtime_binding.clone())
    }

    #[cfg(test)]
    pub(in crate::viewer::runtime_live) fn set_provider_test_binding(
        &mut self,
        binding: RuntimeBindingV1,
    ) {
        self.provider_lineage_binding = Some(binding);
    }

    #[cfg(test)]
    pub(in crate::viewer::runtime_live) fn provider_test_binding(
        &self,
    ) -> Option<RuntimeBindingV1> {
        self.provider_lineage_binding.clone()
    }

    /// Deliver only an owner-authenticated committed goal to the existing
    /// runner. Failed delivery blocks the turn and is retried, never cached as
    /// success; local non-chain prompt profiles remain unchanged.
    pub(in crate::viewer::runtime_live) fn sync_canonical_goal_prompt(
        &mut self,
    ) -> Result<(), String> {
        let current = self
            .provider_service_projection
            .as_ref()
            .and_then(|view| view.canonical_agent_chat.as_ref())
            .and_then(|chat| {
                chat.goal
                    .as_ref()
                    .filter(|goal| matches!(goal.status.as_str(), "accepted" | "blocked"))
                    .map(|goal| (chat.agent_id.clone(), Some(goal.intent_id.clone())))
            });
        if current == self.canonical_goal_prompt_applied {
            return Ok(());
        }
        let agent = current
            .as_ref()
            .or(self.canonical_goal_prompt_applied.as_ref())
            .map(|(agent, _)| agent.clone());
        if let Some(agent) = agent {
            let profile = self
                .prompt_profiles
                .get(&agent)
                .cloned()
                .unwrap_or_else(|| AgentPromptProfile::for_agent(agent));
            self.apply_prompt_profile_to_driver(&profile)?;
        }
        self.canonical_goal_prompt_applied = current;
        Ok(())
    }

    pub(in crate::viewer::runtime_live) fn apply_prompt_profile_to_driver(
        &mut self,
        profile: &AgentPromptProfile,
    ) -> Result<(), String> {
        let hosted_local_mock_provider_context_ready = self.hosted_local_mock_test_lane
            && self
                .provider_contexts
                .get(profile.agent_id.as_str())
                .is_some_and(|context| {
                    context
                        .turn_context
                        .validate_for_agent(profile.agent_id.as_str())
                        .is_ok()
                        && context.request_context.validate_production_lane().is_ok()
                        && context.request_context.agent_subject == profile.agent_id
                        && self
                            .provider_lineage_binding
                            .as_ref()
                            .is_some_and(|binding| {
                                binding == &context.request_context.runtime_binding
                            })
                });
        if let Some(RuntimeDecisionRunner::Builtin(runner)) = self.runner.as_mut() {
            runner
                .set_prompt_overrides(
                    profile.agent_id.as_str(),
                    profile.system_prompt_override.clone(),
                    profile.short_term_goal_override.clone(),
                    profile.long_term_goal_override.clone(),
                )
                .map_err(|error| format!("prompt override enqueue failed: {error}"))?;
            return Ok(());
        }
        if let Some(RuntimeDecisionRunner::ProviderBacked(runner)) = self.runner.as_mut() {
            // ProviderBacked remains denied in production.  The only native
            // exception is the explicitly admitted Hosted local-mock test
            // lane, and only while the sidecar still holds a validated
            // Runtime-installed outer context for this exact Agent.  The
            // context check prevents the lane marker (or backend name) from
            // becoming a standalone prompt-control grant.
            if !hosted_local_mock_provider_context_ready {
                return Err(
                    "prompt control is unsupported for ProviderBacked runtime without an admitted Hosted local-mock Runtime context"
                        .to_string(),
                );
            }
            runner
                .set_prompt_overrides(
                    profile.agent_id.as_str(),
                    profile.system_prompt_override.clone(),
                    profile.short_term_goal_override.clone(),
                    profile.long_term_goal_override.clone(),
                )
                .map_err(|error| format!("prompt override enqueue failed: {error}"))?;
            return Ok(());
        }
        if self.hosted_local_mock_test_lane
            && env_requests_provider_backend()
            && self.runner.is_none()
        {
            return Err("llm runner is not initialized".to_string());
        }
        Ok(())
    }

    pub(super) fn ensure_player_runner(
        &mut self,
        world: &RuntimeWorld,
        config: &WorldConfig,
        registration_error: impl FnOnce(String) -> String,
    ) -> Result<(), String> {
        if self.provider_service_required {
            // Hosted wait/resume consumes this authenticated observation. A
            // local world must never stand in for a missing service projection.
            self.refresh_observation_view(world, config)?;
            self.ensure_runner_initialized()
        } else {
            // Drop any previous observation. Decisions refresh after feedback
            // and wake recovery and must not reuse a preflight-time snapshot.
            self.observation_view = None;
            self.register_runner_agents(RegistrationSource::Offline(world))
        }
        .map_err(registration_error)
    }

    pub(super) fn ensure_runner_initialized(&mut self) -> Result<(), String> {
        self.register_runner_agents(RegistrationSource::Projected)
    }

    fn register_runner_agents(&mut self, source: RegistrationSource<'_>) -> Result<(), String> {
        let mut roster = match source {
            RegistrationSource::Offline(world) => {
                RunnerRoster::offline(world, self.runtime_seed_model.as_deref())
            }
            RegistrationSource::Projected => RunnerRoster::projected(
                self.observation_view
                    .as_ref()
                    .ok_or_else(|| "observation view not initialized".to_string())?,
            ),
        };
        let provider_settings = provider_settings_from_env()?;
        if self.runner.is_none() {
            self.runner = Some(match provider_settings.as_ref() {
                Some(_) => {
                    RuntimeDecisionRunner::ProviderBacked(AsyncAgentRunner::with_default_capacity())
                }
                None => RuntimeDecisionRunner::Builtin(AsyncAgentRunner::with_default_capacity()),
            });
        }
        let runner = self
            .runner
            .as_mut()
            .ok_or_else(|| "llm runner not initialized".to_string())?;
        let mut agent_ids = std::mem::take(&mut roster.ids);
        agent_ids.sort();
        for agent_id in agent_ids {
            match runner {
                RuntimeDecisionRunner::Builtin(runner) => {
                    let w2_sync = roster.world_state.map(|s| {
                        oasis7_world_service::projection::phase4_wave2_surface::resolve_wave2_agent_doctrines(s, &agent_id)
                    });
                    if runner.has_agent(agent_id.as_str()) {
                        if let (Some(dh), Some((m, cards, g))) =
                            (self.wave2_doctrine_handles.get(&agent_id), w2_sync)
                        {
                            dh.push(m, cards, g);
                        }
                        self.provider_agent_ids.insert(agent_id);
                        continue;
                    }
                    let mut config = LlmAgentConfig::from_default_sources_for_agent(
                        agent_id.as_str(),
                    )
                    .map_err(|err| format!("llm init failed for {}: {:?}", agent_id, err))?;
                    config.timeout_ms = resolve_runtime_live_llm_timeout_ms(config.timeout_ms);
                    let client = OpenAiChatCompletionClient::from_config(&config)
                        .map_err(|err| format!("llm init failed for {}: {:?}", agent_id, err))?;
                    let mut behavior =
                        LlmAgentBehavior::new(agent_id.clone(), config.clone(), client);
                    if roster.phase4_mode.is_active() {
                        behavior.set_phase4_playability_escort(
                            roster.phase4_mode,
                            oasis7_agent_api::phase4_playability_escort::IdlePostureV1::TrickleHarvest,
                        );
                    }
                    let dh = behavior.doctrine_sync_handle();
                    if let Some((m, cards, g)) = w2_sync {
                        behavior.configure_phase4_wave2_doctrines(m, cards, g);
                    }
                    self.wave2_doctrine_handles.insert(agent_id.clone(), dh);
                    let profile = self.prompt_profiles.get(agent_id.as_str());
                    behavior.apply_prompt_overrides(
                        profile.and_then(|profile| profile.system_prompt_override.clone()),
                        profile
                            .and_then(|profile| profile.short_term_goal_override.clone())
                            .or_else(|| Some(runtime_live_phase1_short_term_goal())),
                        profile.and_then(|profile| profile.long_term_goal_override.clone()),
                    );
                    behavior.restore_long_term_memory_entries(roster.memory(&agent_id));
                    runner
                        .register(behavior)
                        .map_err(|error| format!("builtin agent init failed: {error}"))?;
                    // The async Builtin runner deliberately enters the same
                    // cognition-context preparation/feedback lifecycle as
                    // ProviderBacked. The set is retained under the historic
                    // provider-prefixed field until that storage is renamed.
                    self.provider_agent_ids.insert(agent_id);
                }
                RuntimeDecisionRunner::ProviderBacked(runner) => {
                    if runner.has_agent(agent_id.as_str()) {
                        self.provider_agent_ids.insert(agent_id);
                        continue;
                    }
                    let settings = provider_settings.as_ref().ok_or_else(|| {
                        "provider runner selected without resolved settings".to_string()
                    })?;
                    let adapter = ProviderLoopbackAdapter::new_with_transport(
                        settings.base_url.as_str(),
                        settings.auth_token.as_deref(),
                        settings.connect_timeout_ms,
                        settings.provider_transport.as_str(),
                    )
                    .map_err(|err| format!("provider init failed for {}: {}", agent_id, err))?;
                    let adapter =
                        if let Some(store) = self.provider_original_material_store.as_ref() {
                            adapter.with_original_material_store(store.clone())
                        } else {
                            adapter
                        };
                    let behavior = ProviderBackedAgentBehavior::new(
                        agent_id.clone(),
                        adapter,
                        provider_phase1_action_catalog(),
                    )
                    .require_continuous_request_context()
                    .with_provider_config_ref(format!(
                        "provider://{}/runtime-live/{}",
                        settings.provider_transport, agent_id
                    ))
                    .with_agent_profile(settings.agent_profile.clone())
                    .with_execution_mode(settings.execution_mode)
                    .with_timeout_budget_ms(settings.decision_timeout_ms)
                    .with_environment_class("runtime_live")
                    .with_memory_summary(provider_phase1_memory_summary());
                    runner
                        .register(behavior)
                        .map_err(|error| format!("provider agent init failed: {error}"))?;
                    self.provider_agent_ids.insert(agent_id);
                }
            }
        }
        Ok(())
    }
}

#[test]
fn offline_runner_roster_matches_projection_without_admitting_seed_only_agents() {
    use oasis7_simulator::{Agent, LongTermMemoryEntry};

    let mut world = crate::world::new();
    for agent_id in ["agent-b", "agent-a"] {
        world.submit_action(RuntimeAction::RegisterAgent {
            agent_id: agent_id.into(),
            pos: GeoPos::new(0, 0, 0),
        });
    }
    world.step().expect("create runtime agents");
    let mut seed = WorldModel::default();
    seed.agents.insert(
        "seed-only".into(),
        Agent::new("seed-only", "loc", GeoPos::new(0, 0, 0)),
    );
    let entry = LongTermMemoryEntry::new("memory", 4, "retained");
    seed.agent_long_term_memories
        .insert("agent-a".into(), vec![entry.clone()]);
    let mut sidecar = RuntimeLlmSidecar::new(ViewerLiveDecisionMode::Llm);
    sidecar.runtime_seed_model = Some(seed.into());
    sidecar
        .refresh_observation_view(&world, &WorldConfig::default())
        .expect("projection oracle");
    let projected = RunnerRoster::projected(sidecar.observation_view.as_ref().unwrap());
    let mut offline = RunnerRoster::offline(&world, sidecar.runtime_seed_model.as_deref());
    offline.ids.sort();
    assert_eq!(offline.ids, ["agent-a", "agent-b"]);
    assert_eq!(offline.ids.len(), projected.ids.len());
    for id in &offline.ids {
        assert!(projected.ids.contains(id));
        assert_eq!(offline.memory(id), projected.memory(id));
    }
    assert_eq!(offline.memory("agent-a"), &[entry]);
    assert!(offline.memory("agent-b").is_empty());
    assert!(
        RunnerRoster::offline(&world, None)
            .memory("agent-a")
            .is_empty()
    );
}
