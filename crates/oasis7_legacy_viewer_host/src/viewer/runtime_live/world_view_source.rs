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
                            &self.world.journal().events,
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
        let config = self.config.world_service.as_ref()?;
        let reader = config.read_authority().ok()?;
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
            committed_height: 41,
            world: server.world.clone(),
            verified_view: server.verified_world_view.as_ref().unwrap().clone(),
            service_events: Vec::new(),
            intent_results: Vec::new(),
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
        server.world = oasis7_runtime_host::world::new_with_state(mirror);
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
        server.world = oasis7_runtime_host::world::new_with_state(local);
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

    #[test]
    fn missing_public_history_with_verified_nonzero_cursor_is_unavailable() {
        let server = fixture();
        assert!(
            server
                .verified_world_view
                .as_ref()
                .unwrap()
                .projection()
                .events
                .is_empty()
        );
        assert_eq!(
            server.public_world_feed(None, 50).status,
            crate::viewer::WorldFeedStatus::Unavailable
        );
    }

    fn install_fixture_history(
        server: &mut ViewerRuntimeLiveServer,
        ids: &[u64],
        revision: &str,
        permission: u64,
    ) {
        let config = server.config.world_service.as_ref().unwrap().clone();
        let old = server.verified_world_view.as_ref().unwrap();
        let mut version = old.version().clone();
        version.projection_revision = revision.into();
        version.commit.binding.permission_generation = permission;
        let mut continuation = old.continuation().clone();
        continuation.sequence = ids.last().copied().unwrap_or(0);
        continuation.commit = version.commit.clone();
        let mut projection = old.projection().clone();
        projection.events = ids
            .iter()
            .map(|id| crate::runtime::WorldEvent {
                id: *id,
                time: *id,
                caused_by: None,
                body: crate::runtime::WorldEventBody::SnapshotCreated(
                    crate::runtime::SnapshotMeta {
                        journal_len: *id as usize,
                    },
                ),
            })
            .collect();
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
        server.verified_world_view = Some(authenticated_fixture_view(
            response,
            &request,
            &config,
            ReadEvidencePolicy::Ordinary,
        ));
    }

    #[test]
    fn public_history_cursor_survives_new_projection_but_rejects_permission_change() {
        let mut server = fixture();
        install_fixture_history(&mut server, &[1], "first", 1);
        let first = server.public_world_feed(None, 50);
        assert_eq!(first.status, crate::viewer::WorldFeedStatus::Ready);
        install_fixture_history(&mut server, &[1, 2], "changed-content-digest", 1);
        let next = server.public_world_feed(Some(&first.cursor), 50);
        assert_eq!(next.status, crate::viewer::WorldFeedStatus::Replay);
        assert_eq!(
            next.events
                .iter()
                .map(|event| event.event_seq)
                .collect::<Vec<_>>(),
            vec![2]
        );
        install_fixture_history(&mut server, &[1, 2], "changed-content-digest", 2);
        assert_eq!(
            server.public_world_feed(Some(&next.cursor), 50).status,
            crate::viewer::WorldFeedStatus::Gap
        );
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
    fn fixture() -> ViewerRuntimeLiveServer {
        fixture_bound(1, 1, false)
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
        server.world = oasis7_runtime_host::world::new_with_state(state);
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
            oasis7_world_service::projection::from_world(&server.world, None).unwrap();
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
        server.install_published_recovery_view(authenticated_fixture_view(
            response,
            &request,
            &config,
            if controlled {
                ReadEvidencePolicy::AllowControlledPrerequisite
            } else {
                ReadEvidencePolicy::Ordinary
            },
        ));
        server.config.world_service = Some(config);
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

    #[test]
    fn displaced_snapshot_ack_is_public_and_bound_to_the_old_published_cut() {
        let mut server = fixture_owned(41, 1, false, true);
        let owner_key = owner_test_key();
        let [register, _, rotate, _] = lifecycle_commands(&owner_key, &hex::encode([6; 32]));
        server.handle_authoritative_recovery(register).unwrap();
        assert_eq!(
            server
                .canonical_session_agent("owner", &owner_key)
                .as_deref(),
            Some("a")
        );

        replace_session_view_from_provider_read(&mut server, "newer-owner-revoked");
        assert!(server.published_verified_service_view().is_none());
        assert_eq!(
            server
                .handle_authoritative_recovery(rotate)
                .unwrap_err()
                .code,
            "canonical_owner_not_ready"
        );
        assert_eq!(
            server.session_policy.active_session_public_key("owner"),
            Some(owner_key.as_str())
        );

        server
            .llm_sidecar
            .agent_player_bindings
            .insert("a".into(), "unpublished-owner".into());
        server
            .llm_sidecar
            .agent_public_key_bindings
            .insert("a".into(), hex::encode([6; 32]));
        server
            .llm_sidecar
            .player_auth_last_nonce
            .insert("unpublished-owner".into(), 99);
        let mut session = RuntimeLiveSession::new();
        session.current_player_id = Some("owner".into());
        session.subscribed.insert(ViewerStream::Snapshot);
        let mut wire = Vec::new();
        server
            .handle_request_with_chain_prime(
                ViewerRequest::RequestSnapshot,
                &mut session,
                &mut wire,
                Some(Ok(())),
            )
            .unwrap();
        let replies: Vec<ViewerResponse> = serde_json::Deserializer::from_slice(&wire)
            .into_iter()
            .map(Result::unwrap)
            .collect();
        let [
            ViewerResponse::Snapshot { snapshot },
            ViewerResponse::AuthoritativeRecoveryAck { ack },
        ] = replies.as_slice()
        else {
            panic!("expected an ordered Snapshot and published recovery Ack");
        };
        assert_eq!(ack.status, AuthoritativeRecoveryStatus::CatchUpReady);
        assert_eq!(ack.snapshot_height, 41);
        assert_eq!(ack.snapshot_hash, "root");
        assert_eq!(ack.log_cursor, 1);
        assert_eq!(ack.acknowledged_at_tick, snapshot.time);
        let public = snapshot.player_gameplay.as_ref().unwrap();
        assert!(public.agent_claim.is_none() && public.canonical_agent_chat.is_none());
        assert!(snapshot.model.agent_player_bindings.is_empty());
        assert!(snapshot.model.agent_player_public_key_bindings.is_empty());
        assert!(snapshot.model.player_auth_last_nonce.is_empty());
        assert_eq!(
            server.llm_sidecar.player_auth_last_nonce["unpublished-owner"],
            99
        );
        let mut spatial_session = RuntimeLiveSession::new();
        spatial_session.chain_runtime_authoritatively_primed = true;
        let mut spatial_wire = Vec::new();
        server
            .handle_request_with_chain_prime(
                ViewerRequest::RequestWorldView {
                    query: serde_json::json!({"request_generation":"signed-cut","page_size":10}),
                },
                &mut spatial_session,
                &mut spatial_wire,
                None,
            )
            .unwrap();
        let ViewerResponse::WorldView { view } = serde_json::from_slice(&spatial_wire).unwrap()
        else {
            panic!("expected a spatial projection");
        };
        assert_eq!(
            view["source_binding"]["version"]["commit"]["position"],
            "41"
        );
        assert_eq!(view["entities"][0]["entity_id"], "a");
        assert!(spatial_session.last_world_service_snapshot.is_none());
        assert!(!view.to_string().contains("unpublished-owner"));
        let (version, cursor) = session.last_world_service_snapshot.unwrap();
        assert_eq!(version.commit.position, 41);
        assert_eq!(cursor.sequence, 1);

        let mut mirror = server.world.state().clone();
        mirror.reputation_scores.insert("a".into(), 100);
        server.world = oasis7_runtime_host::world::new_with_state(mirror);
        let responses = initial_snapshot_responses(&mut server, ViewerStream::Snapshot);
        assert!(responses.iter().any(|reply| matches!(reply,
            ViewerResponse::AuthoritativeRecoveryError { error } if error.code == "source_unavailable"
        )));
        server
            .config
            .world_service
            .as_mut()
            .unwrap()
            .read_private_key_hex = hex::encode([8; 32]);
        assert!(server.displaced_snapshot_recovery_view().is_none());
    }

    #[test]
    fn initial_recovery_cursor_uses_verified_root_position_sequence_and_tick() {
        let mut server = fixture_bound(41, 1, false);
        server.last_chain_committed_height = 41;
        let mut mirror = server.world.state().clone();
        mirror.time = 90;
        server.world = oasis7_runtime_host::world::new_with_state(mirror);
        // An events-only connection requests a cursor without a snapshot body.
        // A divergent local compatibility mirror cannot define that cursor.
        let responses = initial_snapshot_responses(&mut server, ViewerStream::Events);
        let ack = responses
            .iter()
            .find_map(|response| match response {
                ViewerResponse::AuthoritativeRecoveryAck { ack } => Some(ack),
                _ => None,
            })
            .expect("verified initial recovery ack");
        assert_eq!(ack.status, AuthoritativeRecoveryStatus::CatchUpReady);
        assert_eq!(ack.snapshot_hash, "root");
        assert_eq!(ack.snapshot_height, 41);
        assert_eq!(ack.log_cursor, 1);
        assert_eq!(ack.acknowledged_at_tick, 0);
        assert!(ack.stable_batch_id.is_none());
    }

    #[test]
    fn snapshot_model_borrows_published_state_before_recovery_and_drops_local_bindings() {
        let mut server = fixture();
        let mut mirror = server.world.state().clone();
        mirror
            .node_identity_bindings
            .insert("local".into(), "key".into());
        mirror
            .node_main_token_account_bindings
            .insert("local".into(), "account".into());
        server.world = oasis7_runtime_host::world::new_with_state(mirror);

        let mut embedded = server.world.snapshot();
        let published = server.published_verified_service_view().unwrap();
        assert!(std::ptr::eq(
            server
                .published_snapshot_state(&mut embedded, false)
                .unwrap(),
            &published.projection().state
        ));
        // Ordinary pushes and scope snapshots do not run recovery afterwards.
        let mut outbound = server.compat_snapshot_for_session(&mut RuntimeLiveSession::new());
        let actual = outbound.runtime_snapshot.as_ref().unwrap();
        assert!(!actual.state.node_identity_bindings.contains_key("local"));
        assert!(
            !actual
                .state
                .node_main_token_account_bindings
                .contains_key("local")
        );
        assert!(
            server
                .world
                .state()
                .node_identity_bindings
                .contains_key("local")
        );
        assert_eq!(outbound.journal_len, embedded.journal_len);
        assert_eq!(outbound.next_action_id, embedded.next_action_id.max(1));
        assert_eq!(
            outbound.next_event_id,
            embedded.last_event_id.saturating_add(1).max(1)
        );
        assert_eq!(
            outbound.chain_resource_manifest,
            embedded.chain_resource_manifest
        );
        assert!(
            server
                .initial_snapshot_recovery(Some(&outbound))
                .unwrap()
                .is_some()
        );

        // Recovery must verify the exact transmitted data, never repair a
        // mutated wire state after model construction.
        outbound
            .runtime_snapshot
            .as_mut()
            .unwrap()
            .state
            .node_identity_bindings
            .insert("local".into(), "forged".into());
        assert!(
            server
                .initial_snapshot_recovery(Some(&outbound))
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn displaced_snapshot_state_is_only_available_for_public_rendering() {
        let mut server = fixture_owned(41, 1, false, true);
        replace_session_view_from_provider_read(&mut server, "newer-owner-revoked");
        let mut embedded = server.world.snapshot();
        assert!(
            server
                .published_snapshot_state(&mut embedded, false)
                .is_none()
        );
        assert!(std::ptr::eq(
            server
                .published_snapshot_state(&mut embedded, true)
                .unwrap(),
            &server
                .displaced_snapshot_recovery_view()
                .unwrap()
                .projection()
                .state
        ));
    }

    #[test]
    fn rejected_snapshot_source_keeps_both_original_mirror_bindings() {
        let server = fixture();
        let mut embedded = server.world.snapshot();
        embedded.state.reputation_scores.insert("a".into(), 20);
        embedded
            .state
            .node_identity_bindings
            .insert("local".into(), "key".into());
        embedded
            .state
            .node_main_token_account_bindings
            .insert("local".into(), "account".into());
        let before = embedded.state.clone();
        assert!(
            server
                .published_snapshot_state(&mut embedded, true)
                .is_none()
        );
        assert!(embedded.state == before);
    }

    #[test]
    fn initial_recovery_refuses_unverified_or_mismatched_snapshot_source() {
        for mode in [
            "no-view",
            "reader",
            "stale-height",
            "unpublished-branch",
            "unpublished-root",
            "unpublished-continuation",
            "diverged-snapshot",
            "diverged-non-spatial",
            "controlled",
        ] {
            let mut server = fixture_bound(41, 1, mode == "controlled");
            server.last_chain_committed_height = 41;
            match mode {
                "no-view" => server.verified_world_view = None,
                "reader" => {
                    server
                        .config
                        .world_service
                        .as_mut()
                        .unwrap()
                        .read_private_key_hex = hex::encode([8; 32]);
                }
                "stale-height" => server.last_chain_committed_height = 40,
                "unpublished-branch" | "unpublished-root" | "unpublished-continuation" => {
                    replace_session_view_from_provider_read(&mut server, mode);
                }
                "diverged-snapshot" => {
                    let mut mirror = server.world.state().clone();
                    mirror.agents.get_mut("a").unwrap().state.pos.x_cm += 1;
                    server.world = oasis7_runtime_host::world::new_with_state(mirror);
                }
                "diverged-non-spatial" => {
                    let mut mirror = server.world.state().clone();
                    mirror.reputation_scores.insert("a".into(), 20);
                    assert_eq!(
                        spatial_state_digest(&mirror),
                        spatial_state_digest(server.world.state())
                    );
                    server.world = oasis7_runtime_host::world::new_with_state(mirror);
                }
                _ => {}
            }
            let responses = initial_snapshot_responses(&mut server, ViewerStream::Snapshot);
            assert!(
                responses.iter().any(|response| matches!(
                    response, ViewerResponse::AuthoritativeRecoveryError { error }
                        if error.code == "source_unavailable"
                )),
                "{mode}"
            );
            assert!(
                responses.iter().all(|response| !matches!(
                    response,
                    ViewerResponse::AuthoritativeRecoveryAck { .. }
                )),
                "{mode}"
            );
        }
    }

    #[test]
    fn initial_recovery_keeps_matching_service_snapshot_and_offline_cursor() {
        let mut remote = fixture_bound(41, 1, false);
        remote.last_chain_committed_height = 41;
        let mut offline = ViewerRuntimeLiveServer::new(ViewerRuntimeLiveServerConfig::new(
            WorldScenario::Minimal,
        ))
        .unwrap();
        let offline_cursor = offline.offline_recovery_cursor().unwrap();
        for (server, expected_root, expected_height, expected_cursor) in [
            (&mut remote, "root", 41, 1),
            (
                &mut offline,
                offline_cursor.snapshot_hash.as_str(),
                offline_cursor.snapshot_height,
                offline_cursor.log_cursor,
            ),
        ] {
            let responses = initial_snapshot_responses(server, ViewerStream::Snapshot);
            let [
                ViewerResponse::Snapshot { snapshot },
                ViewerResponse::AuthoritativeRecoveryAck { ack },
            ] = responses.as_slice()
            else {
                panic!("expected snapshot followed by recovery ack")
            };
            assert_eq!(ack.acknowledged_at_tick, snapshot.time);
            assert_eq!(ack.snapshot_hash, expected_root);
            assert_eq!(ack.snapshot_height, expected_height);
            assert_eq!(ack.log_cursor, expected_cursor);
            if let Some(view) = &server.verified_world_view {
                assert!(
                    snapshot.runtime_snapshot.as_ref().unwrap().state == view.projection().state
                );
            }
        }
    }

    #[test]
    fn verified_source_binds_current_to_actual_snapshot_without_private_reader_identity() {
        let mut server = fixture();
        let source = server.world_view_source_authority("alice");
        assert!(source.current());
        assert_eq!(source.source_ref(), "verified_world_service_cut");
        let snapshot = server.compat_snapshot_for_session(&mut RuntimeLiveSession::new());
        assert!(source.validate_snapshot(&snapshot));
        let mut tampered = snapshot.clone();
        tampered.model.agents.get_mut("a").unwrap().pos.x_cm += 1;
        assert!(!source.validate_snapshot(&tampered));
        let mut missing = snapshot.clone();
        missing.runtime_snapshot = None;
        assert!(!source.validate_snapshot(&missing));
        assert_eq!(
            source.binding().unwrap()["version"]["commit"]["position"],
            "1"
        );
        let wire = source.binding().unwrap().to_string();
        assert!(!wire.contains("local-read-authority"));
        assert!(!wire.contains(&hex::encode([7; 32])));
    }
    #[test]
    fn stale_local_projection_or_reader_config_cannot_promote_remote_freshness() {
        let mut server = fixture();
        let mut changed = server.world.state().clone();
        changed.agents.get_mut("a").unwrap().state.pos.x_cm += 1;
        server.world = oasis7_runtime_host::world::new_with_state(changed);
        assert!(!server.world_view_source_authority("alice").current());
        let mut server = fixture();
        server
            .config
            .world_service
            .as_mut()
            .unwrap()
            .read_private_key_hex = hex::encode([8; 32]);
        assert!(!server.world_view_source_authority("alice").current());
        let first = fixture().world_view_source_authority("alice");
        let config = server.config.world_service.as_ref().unwrap();
        let view = server.verified_world_view.as_ref().unwrap();
        let response = ReadWorldViewResponse {
            contract_version: WORLD_SERVICE_CONTRACT_VERSION,
            formal_profile: None,
            formal_proof: None,
            execution_evidence_scope: view.execution_evidence_scope().map(str::to_owned),
            version: view.version().clone(),
            logical_tick: view.logical_tick(),
            continuation: view.continuation().clone(),
            view: view.projection().clone(),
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
        server.verified_world_view = Some(authenticated_fixture_view(
            response,
            &request,
            config,
            ReadEvidencePolicy::Ordinary,
        ));
        let rebound = server.world_view_source_authority("alice");
        assert!(rebound.current());
        assert_ne!(
            first.scope_key(),
            rebound.scope_key(),
            "new reader identity must not reuse old cache"
        );
        assert_eq!(
            first.binding(),
            rebound.binding(),
            "private reader binding stays out of wire data"
        );
        let mut server = fixture();
        server.config.world_service.as_mut().unwrap().scope_id = "agent:a".into();
        assert!(!server.world_view_source_authority("alice").current());
        let mut server = fixture();
        server.config.world_id = "other-world".into();
        assert!(!server.world_view_source_authority("alice").current());
    }
    #[test]
    fn audience_and_viewer_epoch_fence_frozen_scope_without_using_commit_position() {
        let mut server = fixture();
        let first = server.world_view_source_authority("alice");
        assert_ne!(
            first.scope_key(),
            server.world_view_source_authority("bob").scope_key()
        );
        server.reorg_epoch += 1;
        assert_ne!(
            first.scope_key(),
            server.world_view_source_authority("alice").scope_key()
        );
    }
    #[test]
    fn commit_advancement_can_finish_frozen_pages_but_permission_change_cannot() {
        let first = fixture_bound(1, 1, false).world_view_source_authority("alice");
        let next = fixture_bound(2, 1, false).world_view_source_authority("alice");
        assert!(next.current());
        assert_eq!(first.scope_key(), next.scope_key());
        assert_ne!(first.binding(), next.binding());
        let changed = fixture_bound(2, 2, false).world_view_source_authority("alice");
        assert_ne!(first.scope_key(), changed.scope_key());
        assert!(
            !fixture_bound(1, 1, true)
                .world_view_source_authority("alice")
                .current()
        );
    }
    #[test]
    fn display_proof_ignores_private_intent_but_covers_spatial_dependencies() {
        let server = fixture();
        let mut state = server.world.state().clone();
        let digest = spatial_state_digest(&state);
        // Private cognition journals/owner intent are not source authority for geometry.
        let intent=serde_json::from_value(serde_json::json!({"schema_version":2,"agent_id":"a","intent_id":"private","kind":"goal","summary":"PRIVATE_COGNITION","status":"active","source":"owner","logical_time":0,"event_seq":0,"updated_at":0})).unwrap();
        state.agents.get_mut("a").unwrap().intent = Some(intent);
        assert_eq!(digest, spatial_state_digest(&state));
        state.agent_intent_ledger.insert(
            "a".into(),
            state.agents.get("a").unwrap().intent.clone().unwrap(),
        );
        let private_ledger = (0..10_000)
            .map(|i| (format!("PRIVATE_UNRELATED_LEDGER_{i}"), i as i64))
            .collect();
        state.material_ledgers.insert(
            crate::runtime::MaterialLedgerId::Agent("private".into()),
            private_ledger,
        );
        assert_eq!(
            digest,
            spatial_state_digest(&state),
            "unrelated ledgers and private cognition cannot change spatial identity"
        );
        state.module_visual_entities.insert(
            "facility".into(),
            oasis7_agent_api::world_entity::ModuleVisualEntity::default(),
        );
        assert_ne!(digest, spatial_state_digest(&state));
        let mut state = server.world.state().clone();
        state.logistics_routes.insert(
            "route".into(),
            crate::runtime::LogisticsRouteV1 {
                route_id: "route".into(),
                from_ledger: crate::runtime::MaterialLedgerId::World,
                to_ledger: crate::runtime::MaterialLedgerId::Agent("a".into()),
                kind: "freight".into(),
                distance_km: 1,
                priority: Default::default(),
                owner_agent_id: "a".into(),
                available: true,
                capacity_units: 1,
                reserved_capacity_units: 0,
                tariff_electricity_per_unit: 0,
            },
        );
        assert_ne!(digest, spatial_state_digest(&state));
        let mut state = server.world.state().clone();
        state
            .location_anchors
            .insert("site".into(), crate::runtime::LocationAnchorV1::default());
        assert_ne!(digest, spatial_state_digest(&state));
        let mut state = server.world.state().clone();
        state.factory_site_authorities.insert(
            "site".into(),
            crate::runtime::FactorySiteAuthorityV1::default(),
        );
        assert_ne!(digest, spatial_state_digest(&state));
    }
    #[test]
    fn absent_or_unbound_world_service_view_is_unknown() {
        let mut server = fixture();
        server.verified_world_view = None;
        assert!(!server.world_view_source_authority("alice").current());
        let mut server = fixture();
        server.config.world_id.push_str("-mismatch");
        assert!(!server.world_view_source_authority("alice").current());
    }
}
