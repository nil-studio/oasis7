use super::*;
use ed25519_dalek::SigningKey;
use oasis7_agent_api::world_action::GeoPos;

fn origin_pos() -> GeoPos {
    GeoPos {
        x_cm: 0,
        y_cm: 0,
        z_cm: 0,
    }
}

fn register_agent(world: &mut World, agent_id: &str, electricity: i64) {
    world.submit_action(Action::RegisterAgent {
        agent_id: agent_id.to_string(),
        pos: origin_pos(),
    });
    world.step().expect("register agent");
    world
        .set_agent_resource_balance(agent_id, ResourceKind::Electricity, electricity)
        .expect("seed electricity");
}

fn keypair(seed: u8) -> (String, String) {
    let private_key = [seed; 32];
    let public_key = hex::encode(
        SigningKey::from_bytes(&private_key)
            .verifying_key()
            .to_bytes(),
    );
    (hex::encode(private_key), public_key)
}

fn sign(
    electricity_cost: i64,
    data_amount: i64,
    player_id: &str,
    public_key: &str,
    nonce: u64,
    private_key_hex: &str,
) -> String {
    oasis7_proto::collect_data_auth::sign_authorization(
        oasis7_proto::collect_data_auth::COLLECT_DATA_SUBMIT_OPERATION,
        electricity_cost,
        data_amount,
        player_id,
        public_key,
        nonce,
        private_key_hex,
    )
    .expect("sign collect_data authorization")
}

fn assert_unauthenticated_parity(
    world: &World,
    action_id: ActionId,
    collector_agent_id: &str,
    electricity_cost: i64,
    data_amount: i64,
) -> WorldEventBody {
    let action = Action::CollectData {
        collector_agent_id: collector_agent_id.to_string(),
        electricity_cost,
        data_amount,
    };
    let legacy = world
        .action_to_event_economy(action_id, &action, None)
        .expect("legacy collect_data evaluation");
    let candidate = collect_data_to_event(
        world,
        action_id,
        CollectDataRequest {
            collector_agent_id,
            electricity_cost,
            data_amount,
        },
    );
    assert_eq!(candidate, legacy);
    candidate
}

fn assert_authenticated_parity(
    world: &World,
    action_id: ActionId,
    request: CollectDataAuthRequest<'_>,
) -> WorldEventBody {
    let action = Action::CollectDataAuthenticated {
        collector_agent_id: request.business.collector_agent_id.to_string(),
        electricity_cost: request.business.electricity_cost,
        data_amount: request.business.data_amount,
        player_id: request.player_id.to_string(),
        public_key: request.public_key.to_string(),
        nonce: request.nonce,
        signature: request.signature.to_string(),
    };
    let legacy = world
        .action_to_event_economy(action_id, &action, None)
        .expect("legacy authenticated collect_data evaluation");
    let candidate = authenticated_collect_data_to_event(world, action_id, request);
    assert_eq!(candidate, legacy);
    candidate
}

#[test]
fn unauthenticated_collect_data_matches_legacy_across_rejections_and_repeated_execution() {
    let mut world = World::new();
    register_agent(&mut world, "collector", 10);

    // Missing agent takes priority over invalid amounts.
    let missing = assert_unauthenticated_parity(&world, 1, "missing", -3, -5);
    assert_eq!(
        missing,
        WorldEventBody::Domain(DomainEvent::ActionRejected {
            action_id: 1,
            reason: RejectReason::AgentNotFound {
                agent_id: "missing".to_string(),
            },
        })
    );

    // Both amounts non-positive: electricity_cost takes priority.
    let both_invalid = assert_unauthenticated_parity(&world, 2, "collector", 0, -4);
    assert_eq!(
        both_invalid,
        WorldEventBody::Domain(DomainEvent::ActionRejected {
            action_id: 2,
            reason: RejectReason::InvalidAmount { amount: 0 },
        })
    );

    // Data amount non-positive after valid electricity_cost.
    let bad_data = assert_unauthenticated_parity(&world, 3, "collector", 4, 0);
    assert_eq!(
        bad_data,
        WorldEventBody::Domain(DomainEvent::ActionRejected {
            action_id: 3,
            reason: RejectReason::InvalidAmount { amount: 0 },
        })
    );

    // Insufficient electricity.
    let insufficient = assert_unauthenticated_parity(&world, 4, "collector", 11, 5);
    assert_eq!(
        insufficient,
        WorldEventBody::Domain(DomainEvent::ActionRejected {
            action_id: 4,
            reason: RejectReason::InsufficientResource {
                agent_id: "collector".to_string(),
                kind: ResourceKind::Electricity,
                requested: 11,
                available: 10,
            },
        })
    );

    // Success and repeated execution until electricity runs out.
    let ok = assert_unauthenticated_parity(&world, 5, "collector", 6, 9);
    assert_eq!(
        ok,
        WorldEventBody::Domain(DomainEvent::DataCollected {
            collector_agent_id: "collector".to_string(),
            electricity_cost: 6,
            data_amount: 9,
        })
    );

    world.submit_action(Action::CollectData {
        collector_agent_id: "collector".to_string(),
        electricity_cost: 6,
        data_amount: 9,
    });
    world.step().expect("first collect_data step");

    // Second identical execution now fails with InsufficientResource (available = 4).
    let repeated = assert_unauthenticated_parity(&world, 6, "collector", 6, 9);
    assert_eq!(
        repeated,
        WorldEventBody::Domain(DomainEvent::ActionRejected {
            action_id: 6,
            reason: RejectReason::InsufficientResource {
                agent_id: "collector".to_string(),
                kind: ResourceKind::Electricity,
                requested: 6,
                available: 4,
            },
        })
    );
}

#[test]
fn authenticated_collect_data_matches_legacy_precedence_and_replay_protection() {
    let (private_key, public_key) = keypair(71);
    let mut world = World::new();
    register_agent(&mut world, "collector-auth", 12);
    world.submit_action(Action::ClaimStarterOc {
        agent_id: "collector-auth".to_string(),
        player_id: "player-auth".to_string(),
        public_key: Some(public_key.clone()),
        sybil_attestation: None,
    });
    world.step().expect("claim starter OC");

    // 1. Invalid signature + missing agent: signature error takes priority over AgentNotFound.
    let bad_sig = assert_authenticated_parity(
        &world,
        10,
        CollectDataAuthRequest {
            business: CollectDataRequest {
                collector_agent_id: "missing-agent",
                electricity_cost: 5,
                data_amount: 8,
            },
            player_id: "player-auth",
            public_key: &public_key,
            nonce: 1,
            signature: "00",
        },
    );
    assert!(matches!(
        bad_sig,
        WorldEventBody::Domain(DomainEvent::ActionRejected {
            action_id: 10,
            reason: RejectReason::RuleDenied { ref notes },
        }) if notes.iter().any(|n| n.contains("authenticated collect_data signature invalid"))
    ));

    // 2. Valid signature but wrong collector binding + invalid amounts: binding error takes priority.
    let wrong_collector_sig = sign(0, -2, "player-auth", &public_key, 1, &private_key);
    let wrong_binding = assert_authenticated_parity(
        &world,
        11,
        CollectDataAuthRequest {
            business: CollectDataRequest {
                collector_agent_id: "other-agent",
                electricity_cost: 0,
                data_amount: -2,
            },
            player_id: "player-auth",
            public_key: &public_key,
            nonce: 1,
            signature: &wrong_collector_sig,
        },
    );
    assert!(matches!(
        wrong_binding,
        WorldEventBody::Domain(DomainEvent::ActionRejected {
            action_id: 11,
            reason: RejectReason::RuleDenied { ref notes },
        }) if notes
            .iter()
            .any(|n| n.contains("requires exactly one starter OC player/key binding"))
    ));

    // 3. Nonce == 0 + invalid amounts: nonce replay gate takes priority over InvalidAmount.
    let zero_nonce_sig = sign(-1, -2, "player-auth", &public_key, 0, &private_key);
    let zero_nonce = assert_authenticated_parity(
        &world,
        12,
        CollectDataAuthRequest {
            business: CollectDataRequest {
                collector_agent_id: "collector-auth",
                electricity_cost: -1,
                data_amount: -2,
            },
            player_id: "player-auth",
            public_key: &public_key,
            nonce: 0,
            signature: &zero_nonce_sig,
        },
    );
    assert!(matches!(
        zero_nonce,
        WorldEventBody::Domain(DomainEvent::ActionRejected {
            action_id: 12,
            reason: RejectReason::RuleDenied { ref notes },
        }) if notes.iter().any(|n| n.contains("authenticated collect_data nonce replay"))
    ));

    // 4. Valid auth + both amounts invalid: electricity_cost takes priority.
    let both_bad_sig = sign(-3, -7, "player-auth", &public_key, 2, &private_key);
    let both_bad = assert_authenticated_parity(
        &world,
        13,
        CollectDataAuthRequest {
            business: CollectDataRequest {
                collector_agent_id: "collector-auth",
                electricity_cost: -3,
                data_amount: -7,
            },
            player_id: "player-auth",
            public_key: &public_key,
            nonce: 2,
            signature: &both_bad_sig,
        },
    );
    assert_eq!(
        both_bad,
        WorldEventBody::Domain(DomainEvent::ActionRejected {
            action_id: 13,
            reason: RejectReason::InvalidAmount { amount: -3 },
        })
    );

    // 5. Valid auth + insufficient electricity.
    let insuff_sig = sign(15, 4, "player-auth", &public_key, 2, &private_key);
    let insuff = assert_authenticated_parity(
        &world,
        14,
        CollectDataAuthRequest {
            business: CollectDataRequest {
                collector_agent_id: "collector-auth",
                electricity_cost: 15,
                data_amount: 4,
            },
            player_id: "player-auth",
            public_key: &public_key,
            nonce: 2,
            signature: &insuff_sig,
        },
    );
    assert_eq!(
        insuff,
        WorldEventBody::Domain(DomainEvent::ActionRejected {
            action_id: 14,
            reason: RejectReason::InsufficientResource {
                agent_id: "collector-auth".to_string(),
                kind: ResourceKind::Electricity,
                requested: 15,
                available: 12,
            },
        })
    );

    // 6. Valid auth + success.
    let ok_sig = sign(7, 11, "player-auth", &public_key, 2, &private_key);
    let ok = assert_authenticated_parity(
        &world,
        15,
        CollectDataAuthRequest {
            business: CollectDataRequest {
                collector_agent_id: "collector-auth",
                electricity_cost: 7,
                data_amount: 11,
            },
            player_id: "player-auth",
            public_key: &public_key,
            nonce: 2,
            signature: &ok_sig,
        },
    );
    assert_eq!(
        ok,
        WorldEventBody::Domain(DomainEvent::DataCollectedAuthenticated {
            collector_agent_id: "collector-auth".to_string(),
            electricity_cost: 7,
            data_amount: 11,
            player_id: "player-auth".to_string(),
            public_key: public_key.clone(),
            nonce: 2,
            signature: ok_sig.clone(),
        })
    );

    // Commit the authenticated collection so last_nonce advances to 2 and electricity drops to 5.
    world.submit_action(Action::CollectDataAuthenticated {
        collector_agent_id: "collector-auth".to_string(),
        electricity_cost: 7,
        data_amount: 11,
        player_id: "player-auth".to_string(),
        public_key: public_key.clone(),
        nonce: 2,
        signature: ok_sig,
    });
    world.step().expect("commit authenticated collection");

    // 7. Replay nonce (2 <= 2) + invalid amounts: replay error still precedes InvalidAmount.
    let replay_bad_amt_sig = sign(-9, -1, "player-auth", &public_key, 2, &private_key);
    let replay = assert_authenticated_parity(
        &world,
        16,
        CollectDataAuthRequest {
            business: CollectDataRequest {
                collector_agent_id: "collector-auth",
                electricity_cost: -9,
                data_amount: -1,
            },
            player_id: "player-auth",
            public_key: &public_key,
            nonce: 2,
            signature: &replay_bad_amt_sig,
        },
    );
    assert!(matches!(
        replay,
        WorldEventBody::Domain(DomainEvent::ActionRejected {
            action_id: 16,
            reason: RejectReason::RuleDenied { ref notes },
        }) if notes.iter().any(|n| n.contains("authenticated collect_data nonce replay"))
    ));
}

#[derive(Default)]
struct RecordingCollectDataBusinessRead {
    exists: bool,
    available: i64,
    exists_calls: usize,
    balance_calls: usize,
    fail_on_exists: bool,
    fail_on_balance: bool,
}

impl CollectDataBusinessRead for RecordingCollectDataBusinessRead {
    type Error = &'static str;

    fn collector_exists(&mut self, _collector_agent_id: &str) -> Result<bool, Self::Error> {
        self.exists_calls += 1;
        if self.fail_on_exists {
            return Err("budget_or_cancel_on_exists");
        }
        Ok(self.exists)
    }

    fn has_unbuilt_pioneer_lease(
        &mut self,
        _collector_agent_id: &str,
    ) -> Result<bool, Self::Error> {
        Ok(false)
    }

    fn available_electricity(&mut self, _collector_agent_id: &str) -> Result<i64, Self::Error> {
        self.balance_calls += 1;
        if self.fail_on_balance {
            return Err("budget_or_cancel_on_balance");
        }
        Ok(self.available)
    }
}

#[derive(Default)]
struct RecordingCollectDataAuthRead {
    sig_error: Option<&'static str>,
    binding: (usize, bool),
    last_nonce: u64,
    sig_calls: usize,
    binding_calls: usize,
    nonce_calls: usize,
    fail_on_sig: bool,
    fail_on_binding: bool,
    fail_on_nonce: bool,
}

impl CollectDataAuthRead for RecordingCollectDataAuthRead {
    type Error = &'static str;
    type SigError = &'static str;

    fn verify_signature(
        &mut self,
        _request: &CollectDataAuthRequest<'_>,
    ) -> Result<Option<Self::SigError>, Self::Error> {
        self.sig_calls += 1;
        if self.fail_on_sig {
            return Err("budget_or_cancel_on_sig");
        }
        Ok(self.sig_error)
    }

    fn starter_oc_binding(
        &mut self,
        _player_id: &str,
        _public_key: &str,
        _collector_agent_id: &str,
    ) -> Result<(usize, bool), Self::Error> {
        self.binding_calls += 1;
        if self.fail_on_binding {
            return Err("budget_or_cancel_on_binding");
        }
        Ok(self.binding)
    }

    fn last_nonce(&mut self, _player_id: &str, _public_key: &str) -> Result<u64, Self::Error> {
        self.nonce_calls += 1;
        if self.fail_on_nonce {
            return Err("budget_or_cancel_on_nonce");
        }
        Ok(self.last_nonce)
    }
}

#[test]
fn validate_with_preserves_two_phase_short_circuit_and_budget_error_propagation() {
    // Missing collector never touches available_electricity.
    let mut missing = RecordingCollectDataBusinessRead {
        exists: false,
        available: 99,
        ..RecordingCollectDataBusinessRead::default()
    };
    let outcome = ValidatedCollectDataCommand::validate_with(
        &mut missing,
        CollectDataRequest {
            collector_agent_id: "ghost",
            electricity_cost: 0,
            data_amount: -5,
        },
    )
    .unwrap();
    assert_eq!(
        outcome.err(),
        Some(CollectDataBusinessRejection::AgentNotFound("ghost"))
    );
    assert_eq!(missing.exists_calls, 1);
    assert_eq!(missing.balance_calls, 0);

    // Invalid electricity_cost and data_amount short-circuit before available_electricity.
    for (cost, data, expected_amount) in [(0, 5, 0), (-3, 0, -3), (4, 0, 0), (4, -2, -2)] {
        let mut bad_amt = RecordingCollectDataBusinessRead {
            exists: true,
            available: 100,
            ..RecordingCollectDataBusinessRead::default()
        };
        let outcome = ValidatedCollectDataCommand::validate_with(
            &mut bad_amt,
            CollectDataRequest {
                collector_agent_id: "collector",
                electricity_cost: cost,
                data_amount: data,
            },
        )
        .unwrap();
        assert_eq!(
            outcome.err(),
            Some(CollectDataBusinessRejection::InvalidAmount(expected_amount))
        );
        assert_eq!(bad_amt.exists_calls, 1);
        assert_eq!(bad_amt.balance_calls, 0);
    }

    // Insufficient electricity reads phase-2 balance and reports exact available/requested.
    let mut low = RecordingCollectDataBusinessRead {
        exists: true,
        available: 4,
        ..RecordingCollectDataBusinessRead::default()
    };
    let outcome = ValidatedCollectDataCommand::validate_with(
        &mut low,
        CollectDataRequest {
            collector_agent_id: "collector",
            electricity_cost: 5,
            data_amount: 8,
        },
    )
    .unwrap();
    assert_eq!(
        outcome.err(),
        Some(CollectDataBusinessRejection::InsufficientElectricity {
            agent_id: "collector",
            requested: 5,
            available: 4,
        })
    );
    assert_eq!(low.exists_calls, 1);
    assert_eq!(low.balance_calls, 1);

    // Valid request exposes validated inputs and available_electricity without second lookup.
    let mut ok_read = RecordingCollectDataBusinessRead {
        exists: true,
        available: 12,
        ..RecordingCollectDataBusinessRead::default()
    };
    let validated = ValidatedCollectDataCommand::validate_with(
        &mut ok_read,
        CollectDataRequest {
            collector_agent_id: "collector",
            electricity_cost: 5,
            data_amount: 9,
        },
    )
    .unwrap()
    .expect("valid command");
    assert_eq!(validated.collector_agent_id(), "collector");
    assert_eq!(validated.electricity_cost(), 5);
    assert_eq!(validated.data_amount(), 9);
    assert_eq!(validated.available_electricity(), 12);
    assert_eq!(ok_read.exists_calls, 1);
    assert_eq!(ok_read.balance_calls, 1);

    // Budget/cancel error propagation at both read phases.
    let mut exists_err = RecordingCollectDataBusinessRead {
        fail_on_exists: true,
        ..RecordingCollectDataBusinessRead::default()
    };
    assert_eq!(
        ValidatedCollectDataCommand::validate_with(
            &mut exists_err,
            CollectDataRequest {
                collector_agent_id: "collector",
                electricity_cost: 1,
                data_amount: 1,
            },
        )
        .unwrap_err(),
        "budget_or_cancel_on_exists"
    );
    assert_eq!(exists_err.balance_calls, 0);

    let mut balance_err = RecordingCollectDataBusinessRead {
        exists: true,
        fail_on_balance: true,
        ..RecordingCollectDataBusinessRead::default()
    };
    assert_eq!(
        ValidatedCollectDataCommand::validate_with(
            &mut balance_err,
            CollectDataRequest {
                collector_agent_id: "collector",
                electricity_cost: 1,
                data_amount: 1,
            },
        )
        .unwrap_err(),
        "budget_or_cancel_on_balance"
    );
}

#[test]
fn verify_with_preserves_auth_order_messages_and_budget_error_propagation() {
    let request = CollectDataAuthRequest {
        business: CollectDataRequest {
            collector_agent_id: "collector-auth",
            electricity_cost: 5,
            data_amount: 8,
        },
        player_id: "player-auth",
        public_key: "pk-1",
        nonce: 0,
        signature: "sig-1",
    };

    // 1. Signature failure short-circuits before binding and nonce lookups.
    let mut bad_sig = RecordingCollectDataAuthRead {
        sig_error: Some("bad sig"),
        ..RecordingCollectDataAuthRead::default()
    };
    let rej = VerifiedCollectDataAuth::verify_with(&mut bad_sig, &request)
        .unwrap()
        .unwrap_err();
    assert_eq!(
        rej.to_string(),
        "authenticated collect_data signature invalid: bad sig"
    );
    assert_eq!(bad_sig.sig_calls, 1);
    assert_eq!(bad_sig.binding_calls, 0);
    assert_eq!(bad_sig.nonce_calls, 0);

    // 2. Wrong binding (0 matches, wrong actor, or duplicate) short-circuits before nonce lookup.
    for binding in [(0, false), (1, false), (2, true)] {
        let mut bad_binding = RecordingCollectDataAuthRead {
            binding,
            ..RecordingCollectDataAuthRead::default()
        };
        let rej = VerifiedCollectDataAuth::verify_with(&mut bad_binding, &request)
            .unwrap()
            .unwrap_err();
        assert_eq!(
            rej.to_string(),
            format!(
                "authenticated collect_data requires exactly one starter OC player/key binding for collector collector-auth; found {}",
                binding.0
            )
        );
        assert_eq!(bad_binding.sig_calls, 1);
        assert_eq!(bad_binding.binding_calls, 1);
        assert_eq!(bad_binding.nonce_calls, 0);
    }

    // 3. Zero nonce and replayed nonce fail with exact diagnostic.
    for (last_nonce, received) in [(0, 0), (5, 5), (5, 4)] {
        let mut replay = RecordingCollectDataAuthRead {
            binding: (1, true),
            last_nonce,
            ..RecordingCollectDataAuthRead::default()
        };
        let req = CollectDataAuthRequest {
            business: request.business,
            player_id: request.player_id,
            public_key: request.public_key,
            nonce: received,
            signature: request.signature,
        };
        let rej = VerifiedCollectDataAuth::verify_with(&mut replay, &req)
            .unwrap()
            .unwrap_err();
        assert_eq!(
            rej.to_string(),
            format!(
                "authenticated collect_data nonce replay: expected nonce > {last_nonce}, received {received}"
            )
        );
        assert_eq!(replay.nonce_calls, 1);
    }

    // 4. Valid strictly increasing nonce produces typed witness with exact fields.
    let mut ok_auth = RecordingCollectDataAuthRead {
        binding: (1, true),
        last_nonce: 5,
        ..RecordingCollectDataAuthRead::default()
    };
    let ok_req = CollectDataAuthRequest {
        business: request.business,
        player_id: "player-auth",
        public_key: "pk-1",
        nonce: 6,
        signature: "sig-6",
    };
    let witness = VerifiedCollectDataAuth::verify_with(&mut ok_auth, &ok_req)
        .unwrap()
        .expect("verified witness");
    assert_eq!(witness.player_id(), "player-auth");
    assert_eq!(witness.public_key(), "pk-1");
    assert_eq!(witness.nonce(), 6);
    assert_eq!(witness.signature(), "sig-6");

    // 5. Budget/cancel error propagation at each auth read step.
    let mut sig_err = RecordingCollectDataAuthRead {
        fail_on_sig: true,
        ..RecordingCollectDataAuthRead::default()
    };
    assert_eq!(
        VerifiedCollectDataAuth::verify_with(&mut sig_err, &ok_req).err(),
        Some("budget_or_cancel_on_sig")
    );
    assert_eq!(sig_err.binding_calls, 0);

    let mut bind_err = RecordingCollectDataAuthRead {
        fail_on_binding: true,
        ..RecordingCollectDataAuthRead::default()
    };
    assert_eq!(
        VerifiedCollectDataAuth::verify_with(&mut bind_err, &ok_req).err(),
        Some("budget_or_cancel_on_binding")
    );
    assert_eq!(bind_err.nonce_calls, 0);

    let mut nonce_err = RecordingCollectDataAuthRead {
        binding: (1, true),
        fail_on_nonce: true,
        ..RecordingCollectDataAuthRead::default()
    };
    assert_eq!(
        VerifiedCollectDataAuth::verify_with(&mut nonce_err, &ok_req).err(),
        Some("budget_or_cancel_on_nonce")
    );
}
