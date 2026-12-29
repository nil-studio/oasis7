//! Binds display freshness to the verified source actually mapped by Runtime.
use super::*;
use crate::viewer::world_view_authority::{SourceAuthority, spatial_state_digest};
use crate::world_service::verified_view::VerifiedWorldView;

impl ViewerRuntimeLiveServer {
    pub(super) fn world_view_source_authority(&self, audience: &str) -> SourceAuthority {
        if self.config.world_service.is_none() {
            return if self.chain_link_enabled() {
                SourceAuthority::unknown()
            } else {
                spatial_state_digest(self.world.state())
                    .map(|digest| {
                        let source = SourceAuthority::local_bound(digest);
                        let source = match &self.seed_model {
                            Some(model) => source.with_local_terrain(model),
                            None => source,
                        };
                        source.with_events(
                            self.world
                                .local_world()
                                .map(|w| w.journal().events.as_slice())
                                .unwrap_or(&[]),
                            &self.config.world_id,
                            self.reorg_epoch,
                        )
                    })
                    .unwrap_or_else(SourceAuthority::unknown)
            };
        }
        self.published_spatial_source(audience)
            .map(|(_, authority)| authority)
            .unwrap_or_else(SourceAuthority::unknown)
    }

    pub(super) fn published_spatial_source(
        &self,
        audience: &str,
    ) -> Option<(&VerifiedWorldView, SourceAuthority)> {
        let reader = self.configured_service_reader()?;
        let view = self
            .published_verified_service_view()
            .or_else(|| self.displaced_snapshot_recovery_view())?;
        let state = &view.projection().state;
        if state.time != view.logical_tick() || state.time != self.world.state().time {
            return None;
        }
        let digest = spatial_state_digest(state)?;
        // The mirror still fences an out-of-sync publication. Its state is
        // never used to construct the spatial reply.
        if spatial_state_digest(self.world.state()).as_ref() != Some(&digest) {
            return None;
        }
        let version = view.version();
        let execution = &version.commit.binding;
        let audience_hash = blake3::hash(audience.as_bytes()).to_hex().to_string();
        let evidence = if view.formal_commit().is_some() {
            "formal_verified"
        } else {
            "signed_service_assertion"
        };
        let binding = serde_json::json!({"version":version,"viewer_epoch":self.reorg_epoch.to_string(),"audience_hash":audience_hash,"evidence":evidence});
        let scope_binding = serde_json::json!({
            "world":version.commit.world,"provider_world_id":execution.provider_world_id,
            "branch_id":execution.branch_id,"reorg_generation":execution.reorg_generation.to_string(),
            "authority_generation":execution.authority_generation.to_string(),"permission_generation":execution.permission_generation.to_string(),
            "governing_manifest_ref":execution.governing_manifest_ref,"projection_revision":version.projection_revision,
            "visibility_scope":version.visibility_scope,"viewer_epoch":self.reorg_epoch.to_string(),
            "audience_hash":audience_hash,"evidence":evidence,
            "contract_version":oasis7_client_api::world_service::WORLD_SERVICE_CONTRACT_VERSION,
            "reader_binding":reader.cache_partition_key()
        });
        let authority = SourceAuthority::remote(binding, scope_binding, digest).with_events(
            &view.projection().events,
            &self.config.world_id,
            self.reorg_epoch,
        );
        Some((view, authority))
    }
}

#[cfg(test)]
pub(super) mod tests {
    mod flywheel;
    mod metrics;
    mod public_history;
    mod snapshot_model;
    mod subsurface_live;
    use super::*;
    use crate::world_service::{
        client::WorldServiceClientConfig, projection::WorldServiceProjection,
        verified_view::ReadEvidencePolicy,
    };
    use oasis7_client_api::world_service::*;

    fn owner_test_key() -> String {
        hex::encode(
            ed25519_dalek::SigningKey::from_bytes(&[5; 32])
                .verifying_key()
                .to_bytes(),
        )
    }

    #[test]
    fn canonical_binding_survives_signed_registration_renewals_and_reconnect() {
        let mut server = fixture_owned(1, 1, false, true);
        let key = owner_test_key();
        // Seven signed registration renewals cover the same control lease's
        // renewal cadence. Logical time is independent of wall-clock lease age.
        for nonce in 1..=7 {
            let mut request = AuthoritativeSessionRegisterRequest {
                player_id: "owner".into(),
                public_key: Some(key.clone()),
                registration_grant: None,
                auth: None,
                requested_agent_id: None,
                force_rebind: false,
            };
            request.auth = Some(
                crate::viewer::sign_session_register_auth_proof(
                    &request,
                    nonce,
                    &key,
                    &hex::encode([5; 32]),
                )
                .unwrap(),
            );
            let (ack, _) = server
                .handle_authoritative_recovery(AuthoritativeRecoveryCommand::RegisterSession {
                    request,
                })
                .unwrap();
            assert_eq!(ack.agent_id.as_deref(), Some("a"));
            let (ack, _) = server
                .handle_authoritative_recovery(AuthoritativeRecoveryCommand::ReconnectSync {
                    request: AuthoritativeReconnectSyncRequest {
                        player_id: "owner".into(),
                        session_pubkey: Some(key.clone()),
                        last_known_log_cursor: None,
                        expected_reorg_epoch: Some(server.reorg_epoch),
                    },
                })
                .unwrap();
            assert_eq!(ack.agent_id.as_deref(), Some("a"));
        }
        let previous_epoch = server.session_policy.session_epoch("owner");
        let verified = server.verified_world_view.take();
        let mut request = AuthoritativeSessionRegisterRequest {
            player_id: "owner".into(),
            public_key: Some(key.clone()),
            registration_grant: None,
            auth: None,
            requested_agent_id: None,
            force_rebind: false,
        };
        request.auth = Some(
            crate::viewer::sign_session_register_auth_proof(
                &request,
                8,
                &key,
                &hex::encode([5; 32]),
            )
            .unwrap(),
        );
        let error = server
            .handle_authoritative_recovery(AuthoritativeRecoveryCommand::RegisterSession {
                request: request.clone(),
            })
            .unwrap_err();
        assert_eq!(error.code, "canonical_owner_not_ready");
        assert_eq!(server.session_policy.session_epoch("owner"), previous_epoch);
        let error = server
            .handle_authoritative_recovery(AuthoritativeRecoveryCommand::ReconnectSync {
                request: AuthoritativeReconnectSyncRequest {
                    player_id: "owner".into(),
                    session_pubkey: Some(key.clone()),
                    last_known_log_cursor: None,
                    expected_reorg_epoch: Some(server.reorg_epoch),
                },
            })
            .unwrap_err();
        assert_eq!(error.code, "canonical_owner_not_ready");
        server.verified_world_view = verified;
        let (ack, _) = server
            .handle_authoritative_recovery(AuthoritativeRecoveryCommand::RegisterSession {
                request,
            })
            .unwrap();
        assert_eq!(
            ack.agent_id.as_deref(),
            Some("a"),
            "unavailable attempt did not consume the signed nonce"
        );
        assert!(server.llm_sidecar.bound_agent_for_player("owner").is_none());
    }

    fn lifecycle_commands(old_key: &str, new_key: &str) -> [AuthoritativeRecoveryCommand; 4] {
        let mut register = AuthoritativeSessionRegisterRequest {
            player_id: "owner".into(),
            public_key: Some(old_key.into()),
            registration_grant: None,
            auth: None,
            requested_agent_id: None,
            force_rebind: false,
        };
        register.auth = Some(
            crate::viewer::sign_session_register_auth_proof(
                &register,
                7,
                old_key,
                &hex::encode([5; 32]),
            )
            .unwrap(),
        );
        [
            AuthoritativeRecoveryCommand::RegisterSession { request: register },
            AuthoritativeRecoveryCommand::ReconnectSync {
                request: AuthoritativeReconnectSyncRequest {
                    player_id: "owner".into(),
                    session_pubkey: Some(old_key.into()),
                    last_known_log_cursor: None,
                    expected_reorg_epoch: None,
                },
            },
            AuthoritativeRecoveryCommand::RotateSession {
                request: crate::viewer::protocol::AuthoritativeSessionRotateRequest {
                    player_id: "owner".into(),
                    old_session_pubkey: old_key.into(),
                    new_session_pubkey: new_key.into(),
                    rotate_reason: "fixture rotation".into(),
                    rotated_by: None,
                },
            },
            AuthoritativeRecoveryCommand::RevokeSession {
                request: crate::viewer::protocol::AuthoritativeSessionRevokeRequest {
                    player_id: "owner".into(),
                    session_pubkey: Some(new_key.into()),
                    revoke_reason: "fixture revocation".into(),
                    revoked_by: None,
                },
            },
        ]
    }

    #[test]
    fn session_recovery_lifecycle_uses_verified_cursor_tick_and_key_binding() {
        let mut server = fixture_owned(41, 1, false, true);
        let reread = super::super::chain_link::PreparedChainLinkedRuntimeUpdate {
            repeated_read: false,
            verified_view: server.verified_world_view.as_ref().unwrap().clone(),
            service_events: Vec::new(),
            intent_results: Vec::new(),
            participant_admission_active: None,
        };
        replace_session_view_from_provider_read(&mut server, "unpublished-continuation");
        assert!(server.published_verified_service_view().is_none());
        let unchanged = server
            .apply_chain_linked_runtime_update(reread, &mut RuntimeLiveSession::new())
            .unwrap();
        assert!(!unchanged.advanced && unchanged.responses.is_empty());
        assert!(server.published_verified_service_view().is_some());

        let mut mirror = server.world.state().clone();
        mirror.time = 90;
        mirror.starter_oc_claims.clear();
        server
            .world
            .replace_test_world(crate::world::new_with_state(mirror));
        replace_session_view_from_provider_read(&mut server, "same-published-cut");
        let old_key = owner_test_key();
        let new_key = hex::encode([6; 32]);
        let expected = [
            (AuthoritativeRecoveryStatus::SessionRegistered, Some("a")),
            (AuthoritativeRecoveryStatus::CatchUpReady, Some("a")),
            (AuthoritativeRecoveryStatus::SessionRotated, None),
            (AuthoritativeRecoveryStatus::SessionRevoked, None),
        ];
        for (command, (status, agent)) in lifecycle_commands(&old_key, &new_key)
            .into_iter()
            .zip(expected)
        {
            let (ack, _) = server.handle_authoritative_recovery(command).unwrap();
            assert_eq!(ack.status, status);
            assert_eq!(ack.snapshot_height, 41);
            assert_eq!(ack.snapshot_hash, "root");
            assert_eq!(ack.log_cursor, 1);
            assert_eq!(ack.acknowledged_at_tick, 0);
            assert_eq!(ack.agent_id.as_deref(), agent);
        }
    }

    #[test]
    fn session_recovery_lifecycle_preserves_offline_cursor_and_tick() {
        let mut server = ViewerRuntimeLiveServer::new(ViewerRuntimeLiveServerConfig::new(
            WorldScenario::Minimal,
        ))
        .unwrap();
        let mut local = server.world.state().clone();
        local.time = 17;
        server
            .world
            .replace_test_world(crate::world::new_with_state(local));
        let old_key = owner_test_key();
        let new_key = hex::encode([6; 32]);
        for command in lifecycle_commands(&old_key, &new_key) {
            let (ack, _) = server.handle_authoritative_recovery(command).unwrap();
            assert_eq!(ack.snapshot_height, 17);
            assert_eq!(ack.log_cursor, 0);
            assert_eq!(ack.acknowledged_at_tick, 17);
        }
    }

    #[test]
    fn session_recovery_source_mismatch_precedes_session_side_effects() {
        let old_key = owner_test_key();
        let new_key = hex::encode([6; 32]);
        for fault in [
            "missing",
            "unpublished",
            "unpublished-branch",
            "unpublished-root",
            "unpublished-continuation",
            "reader",
            "world",
            "genesis",
            "scope",
            "progress",
            "controlled",
        ] {
            let mut server = fixture_owned(41, 1, fault == "controlled", true);
            server
                .session_policy
                .register_session("owner", &old_key)
                .unwrap();
            let epoch = server.session_policy.session_epoch("owner");
            let mut commands = lifecycle_commands(&old_key, &new_key);
            // Revoke an active key so a skipped source check would mutate it.
            if let AuthoritativeRecoveryCommand::RevokeSession { request } = &mut commands[3] {
                request.session_pubkey = Some(old_key.clone());
            }
            match fault {
                "missing" => server.verified_world_view = None,
                "unpublished" => server.published_recovery_projection = None,
                "unpublished-branch" | "unpublished-root" | "unpublished-continuation" => {
                    replace_session_view_from_provider_read(&mut server, fault);
                }
                "reader" => {
                    server
                        .config
                        .world_service
                        .as_mut()
                        .unwrap()
                        .read_private_key_hex = hex::encode([8; 32])
                }
                "world" => server.config.world_id = "other-world".into(),
                "genesis" => {
                    server
                        .config
                        .world_service
                        .as_mut()
                        .unwrap()
                        .expected_world
                        .genesis_digest = "other-genesis".into();
                }
                "scope" => {
                    server.config.world_service.as_mut().unwrap().scope_id = "other-scope".into();
                }
                "progress" => server.last_chain_committed_height = 40,
                "controlled" => {}
                _ => unreachable!(),
            }
            for command in commands {
                let error = server.handle_authoritative_recovery(command).unwrap_err();
                assert_eq!(error.code, "canonical_owner_not_ready", "{fault}");
                assert_eq!(
                    server.session_policy.session_epoch("owner"),
                    epoch,
                    "{fault}"
                );
                assert_eq!(
                    server.session_policy.active_session_public_key("owner"),
                    Some(old_key.as_str()),
                    "{fault}"
                );
                assert!(server.session_revoke_metadata.is_empty(), "{fault}");
                assert!(
                    !server
                        .llm_sidecar
                        .player_auth_last_nonce
                        .contains_key("owner"),
                    "{fault}"
                );
            }
        }
    }

    fn replace_session_view_from_provider_read(server: &mut ViewerRuntimeLiveServer, fault: &str) {
        let old = server.verified_world_view.as_ref().unwrap();
        let config = server.config.world_service.as_ref().unwrap();
        let mut version = old.version().clone();
        let mut continuation = old.continuation().clone();
        let mut projection = old.projection().clone();
        match fault {
            "unpublished-branch" => version.commit.binding.branch_id = "other-branch".into(),
            "unpublished-root" => version.commit.state_root_ref = "other-root".into(),
            "unpublished-continuation" => continuation.sequence += 1,
            "newer-owner-revoked" => {
                version.commit.position += 1;
                version.commit.state_root_ref = "newer-root".into();
                continuation.sequence += 1;
                projection.state.starter_oc_claims.clear();
            }
            "same-published-cut" => {}
            _ => unreachable!(),
        }
        continuation.commit = version.commit.clone();
        let response = ReadWorldViewResponse {
            contract_version: WORLD_SERVICE_CONTRACT_VERSION,
            formal_profile: None,
            formal_proof: None,
            execution_evidence_scope: None,
            version,
            logical_tick: old.logical_tick(),
            continuation,
            view: projection,
        };
        let request = ReadWorldViewRequest {
            observation_nonce: None,
            formal_anchor: None,
            contract_version: WORLD_SERVICE_CONTRACT_VERSION,
            world: config.expected_world.clone(),
            scope_id: config.scope_id.clone(),
            min_commit: None,
            fixed_commit: None,
            deadline_unix_ms: None,
        };
        let view =
            authenticated_fixture_view(response, &request, config, ReadEvidencePolicy::Ordinary);
        server.replace_working_service_view(view);
        assert_eq!(
            server
                .configured_verified_service_view()
                .unwrap()
                .version()
                .commit
                .position,
            server.last_chain_committed_height + u64::from(fault == "newer-owner-revoked")
        );
    }

    #[test]
    fn verified_canonical_binding_snapshot_never_offers_repeat_claim_with_empty_sidecar() {
        let mut server = fixture_owned(1, 1, false, true);
        let key = owner_test_key();
        server
            .session_policy
            .register_session("owner", &key)
            .unwrap();
        let snapshot = server.compat_snapshot(Some("owner"));
        let gameplay = snapshot.player_gameplay.unwrap();
        assert!(
            gameplay
                .available_actions
                .iter()
                .all(|action| action.action_id != crate::viewer::ACTION_CLAIM_FIRST_AGENT)
        );
        assert!(server.llm_sidecar.bound_agent_for_player("owner").is_none());
        assert_eq!(
            server.canonical_session_agent("owner", &key).as_deref(),
            Some("a")
        );
    }

    #[test]
    fn canonical_session_binding_ignores_empty_sidecar_and_rejects_wrong_authority() {
        let key = owner_test_key();
        let mut server = fixture_owned(1, 1, false, true);
        assert!(server.llm_sidecar.bound_agent_for_player("owner").is_none());
        for _renewal in 0..7 {
            assert_eq!(
                server.canonical_session_agent("owner", &key).as_deref(),
                Some("a")
            );
        }
        assert_eq!(server.canonical_session_agent("other-owner", &key), None);
        assert_eq!(server.canonical_session_agent("owner", "rotated-key"), None);
        server.config.world_service.as_mut().unwrap().scope_id = "other-scope".into();
        assert_eq!(server.canonical_session_agent("owner", &key), None);
        server.config.world_service.as_mut().unwrap().scope_id = "public".into();
        server.verified_world_view = None;
        assert_eq!(server.canonical_session_agent("owner", &key), None);
        let revoked = fixture_owned(2, 1, false, false);
        assert_eq!(revoked.canonical_session_agent("owner", &key), None);
        let controlled = fixture_owned(2, 1, true, true);
        assert_eq!(controlled.canonical_session_agent("owner", &key), None);
    }

    pub(in crate::viewer::runtime_live) fn authenticated_fixture_view(
        response: ReadWorldViewResponse<WorldServiceProjection>,
        request: &ReadWorldViewRequest,
        config: &WorldServiceClientConfig,
        policy: ReadEvidencePolicy,
    ) -> VerifiedWorldView {
        use crate::world_service::{authority, client::RemoteWorldServiceClient};
        let signed =
            authority::sign_read_request(VIEW_PATH, request.clone(), &config.read_private_key_hex)
                .unwrap();
        let digest = authority::request_digest(VIEW_PATH, &signed).unwrap();
        let response =
            authority::sign_service_response(VIEW_PATH, digest, response, &hex::encode([9; 32]))
                .unwrap();
        RemoteWorldServiceClient::new_with_evidence_policy(config.clone(), policy)
            .unwrap()
            .accept_view_response(response, signed)
            .unwrap()
    }
    pub(in crate::viewer::runtime_live) fn fixture() -> ViewerRuntimeLiveServer {
        fixture_bound(1, 1, false)
    }
    #[cfg(feature = "test_tier_full")]
    pub(in crate::viewer::runtime_live) fn owned_fixture() -> (ViewerRuntimeLiveServer, String) {
        (fixture_owned(1, 1, false, true), owner_test_key())
    }
    fn fixture_bound(position: u64, permission: u64, controlled: bool) -> ViewerRuntimeLiveServer {
        fixture_owned(position, permission, controlled, false)
    }
    fn fixture_owned(
        position: u64,
        permission: u64,
        controlled: bool,
        owned: bool,
    ) -> ViewerRuntimeLiveServer {
        let mut server = ViewerRuntimeLiveServer::new(ViewerRuntimeLiveServerConfig::new(
            WorldScenario::Minimal,
        ))
        .unwrap();
        server.config.world_id = "view-world".into();
        let mut state = crate::runtime::WorldState::default();
        state.agents.insert(
            "a".into(),
            crate::runtime::AgentCell::new(
                crate::models::AgentState::new("a", crate::GeoPos::new(10, 20, 30)),
                0,
            ),
        );
        if owned {
            state.starter_oc_claims.insert("a".into(), serde_json::from_value(serde_json::json!({
                "agent_id":"a","player_id":"owner","public_key":owner_test_key(),"amount":0,"claimed_at":0
            })).unwrap());
        }
        server
            .world
            .replace_test_world(crate::world::new_with_state(state));
        let world = WorldIdentity {
            world_id: "view-world".into(),
            genesis_digest: "genesis".into(),
        };
        let config = WorldServiceClientConfig {
            endpoint: "http://127.0.0.1:1".into(),
            trusted_service_public_key: crate::world_service::authority::sign_read_request(
                "fixture",
                (),
                &hex::encode([9; 32]),
            )
            .unwrap()
            .subject_public_key,
            expected_world: world.clone(),
            scope_id: "public".into(),
            read_private_key_hex: hex::encode([7; 32]),
            timeout: Duration::from_secs(1),
            max_response_bytes: 2 * 1024 * 1024,
            formal_read_trust: None,
        };
        let request = ReadWorldViewRequest {
            observation_nonce: None,
            formal_anchor: None,
            contract_version: WORLD_SERVICE_CONTRACT_VERSION,
            world: world.clone(),
            scope_id: "public".into(),
            min_commit: None,
            fixed_commit: None,
            deadline_unix_ms: None,
        };
        let commit = CommitRef {
            world,
            binding: ExecutionBinding {
                provider_world_id: "view-world".into(),
                branch_id: "branch".into(),
                finality_ref: "finality".into(),
                reorg_generation: 0,
                governing_manifest_ref: "manifest".into(),
                authority_generation: 1,
                permission_generation: permission,
            },
            position,
            execution_block_hash: "block".into(),
            state_root_ref: "root".into(),
        };
        let mut projection =
            oasis7_world_service::projection::from_world(server.world.test_world(), None).unwrap();
        projection.runtime_binding = None;
        let response = ReadWorldViewResponse {
            contract_version: WORLD_SERVICE_CONTRACT_VERSION,
            formal_profile: None,
            formal_proof: None,
            execution_evidence_scope: controlled.then(|| {
                crate::world_service::verified_view::CONTROLLED_PREREQUISITE_READ_SCOPE.to_string()
            }),
            version: ProjectionVersion {
                commit: commit.clone(),
                projection_revision: "projection-v1".into(),
                visibility_scope: "public".into(),
            },
            logical_tick: server.world.state().time,
            continuation: EventCursor {
                stream_id: "events".into(),
                scope_id: "public".into(),
                era: 0,
                sequence: 1,
                commit,
            },
            view: projection,
        };
        let view = authenticated_fixture_view(
            response,
            &request,
            &config,
            if controlled {
                ReadEvidencePolicy::AllowControlledPrerequisite
            } else {
                ReadEvidencePolicy::Ordinary
            },
        );
        server.config.world_service = Some(config);
        server.install_test_recovery_view(view);
        server.last_chain_committed_height = position;
        server
    }
    fn initial_snapshot_responses(
        server: &mut ViewerRuntimeLiveServer,
        subscription: ViewerStream,
    ) -> Vec<ViewerResponse> {
        let mut session = RuntimeLiveSession::new();
        session.subscribed.insert(subscription);
        let mut wire = Vec::new();
        server
            .handle_request_with_chain_prime(
                ViewerRequest::RequestSnapshot,
                &mut session,
                &mut wire,
                Some(Ok(())),
            )
            .unwrap();
        let responses: Vec<_> = String::from_utf8(wire)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        if responses.iter().any(|response| matches!(response,
            ViewerResponse::AuthoritativeRecoveryError { error } if error.code == "source_unavailable"))
        {
            assert!(session.last_world_service_snapshot.is_none());
        }
        responses
    }

    mod tail;
}
