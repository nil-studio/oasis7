#[cfg(unix)]
mod unix_tests {
    use std::collections::BTreeMap;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};

    use ed25519_dalek::SigningKey;
    use oasis7_agent_api::game::{
        DecimalU64, GAME_PARTICIPANT_ADMISSION_DOMAIN, GAME_PARTICIPANT_REGISTER_DOMAIN,
        GameIdentityNamespaceV1, GameParticipantAdmissionV1, GameParticipantRegisterV1,
    };
    use oasis7_chain_execution_bridge::execution_bridge::formal_initial::InitialWorldClosure;
    use oasis7_client_api::world_service::{
        SignedReadRequest, WorldIdentity,
        participant_identity_snapshot::{
            IdentitySnapshot, SnapshotIdentityNamespace, SnapshotRpConfig,
        },
        sign_read_request,
    };
    use oasis7_distfs::controlled_authority::formal::FormalWorldIdentityV1;
    use oasis7_runtime::service_admission::{
        participant::{ParticipantEntryPolicyV1, business_digest},
        participant_policy::{PARTICIPANT_MIGRATION_OWNER_DOMAIN, ParticipantMigrationBindingV1},
    };
    use oasis7_runtime::{
        ChainResourceDerivationContext, GovernanceFinalityEpochSnapshot, ReleaseSecurityPolicy,
        World,
    };

    use super::super::*;

    struct TempPrivateDir(PathBuf);

    impl TempPrivateDir {
        fn new(prefix: &str) -> Self {
            let mut rnd = [0u8; 12];
            getrandom::fill(&mut rnd).expect("rng");
            // keep(raw_temp_dir): private_storage::open_root requires a canonical 0700 directory
            let root = std::env::temp_dir()
                .canonicalize()
                .expect("canonical temp_dir")
                .join(format!("o7-gov-cli-{prefix}-{}", hex::encode(rnd)));
            fs::create_dir(&root).expect("create temp root");
            fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).expect("chmod 0700");
            Self(root)
        }

        fn sub(&self, name: &str) -> PathBuf {
            let dir = self.0.join(name);
            fs::create_dir(&dir).expect("create subdir");
            fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).expect("chmod 0700");
            dir
        }
    }

    impl Drop for TempPrivateDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn pub_hex(seed: u8) -> String {
        hex::encode(
            SigningKey::from_bytes(&[seed; 32])
                .verifying_key()
                .to_bytes(),
        )
    }

    fn write_priv(path: &Path, bytes: &[u8]) {
        fs::write(path, bytes).expect("write");
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).expect("chmod 0600");
    }

    fn write_json(path: &Path, val: &impl Serialize) {
        write_priv(path, &serde_json::to_vec_pretty(val).expect("json"));
    }

    fn write_cbor_world(dir: &Path, stem: &str, world: &World) -> (PathBuf, PathBuf) {
        let (snap, jour) = (
            dir.join(format!("{stem}.s.cbor")),
            dir.join(format!("{stem}.j.cbor")),
        );
        write_priv(
            &snap,
            &oasis7_world_state::codec::snapshot_cbor(&world.snapshot()).unwrap(),
        );
        write_priv(
            &jour,
            &oasis7_world_state::codec::journal_cbor(world.journal()).unwrap(),
        );
        (snap, jour)
    }

    fn restore_cbor_world(snap: &Path, jour: &Path) -> World {
        let s = oasis7_world_state::codec::snapshot_from_cbor(&fs::read(snap).unwrap()).unwrap();
        let j = oasis7_world_state::codec::journal_from_cbor(&fs::read(jour).unwrap()).unwrap();
        oasis7_runtime_world_host::world::from_snapshot_with_release_security_policy(
            s,
            j,
            ReleaseSecurityPolicy::production_hardened(),
        )
        .expect("restore production_hardened")
    }

    fn base_world() -> (World, WorldIdentity) {
        let (mut w, _) =
            oasis7_runtime_world_host::bootstrap::bootstrap_formal_release_runtime_world().unwrap();
        let id = WorldIdentity {
            world_id: "stage-s1-cli-world".into(),
            genesis_digest: "c".repeat(64),
        };
        for (node, seed) in [("gov-a", 41u8), ("gov-b", 42u8)] {
            w.bind_node_identity(node, &pub_hex(seed)).unwrap();
        }
        w.set_governance_finality_epoch_snapshot(GovernanceFinalityEpochSnapshot {
            epoch_id: 0,
            threshold: 2,
            min_unique_signers: 2,
            threshold_bps: 10_000,
            signer_node_ids: vec!["gov-a".into(), "gov-b".into()],
            validator_stakes: BTreeMap::from([("gov-a".into(), 100), ("gov-b".into(), 100)]),
            ..Default::default()
        })
        .unwrap();
        w.bind_cognition_runtime(&id.world_id, "main", 0, None, "pending", 0)
            .unwrap();
        let (t, mh) = (w.state().time, w.current_manifest_hash().unwrap());
        let s = w.snapshot_with_chain_resource_context(
            ChainResourceDerivationContext {
                world_id: &id.world_id,
                chain_id: &id.world_id,
                genesis_ref: Some(&id.genesis_digest),
                created_at_height: t,
                manifest_height: t,
                commit_block_hash: None,
                tick: t,
            },
            mh,
            "stage-s1-cli-v1",
        );
        let w = oasis7_runtime_world_host::world::from_snapshot_with_release_security_policy(
            s,
            w.journal().clone(),
            ReleaseSecurityPolicy::production_hardened(),
        )
        .unwrap();
        (w, id)
    }

    fn make_snapshot(epoch: u64) -> IdentitySnapshot {
        let mut s = IdentitySnapshot {
            api_rev: 1,
            identity_namespace: SnapshotIdentityNamespace {
                identity_service_id: "stage-s1-id".into(),
                environment_id: "b1".into(),
            },
            rp_config: SnapshotRpConfig {
                rp_id: "b1.zicui.net".into(),
                allowed_origins: vec!["https://b1.zicui.net".into()],
                version: 1,
                identity_instance_epoch: epoch,
            },
            source_snapshot_epoch: epoch,
            source_watermark: format!("sqlite-content-v1:{epoch}:{}", "f".repeat(64)),
            source_snapshot_digest: String::new(),
            complete: true,
            source_kind: "sqlite_single_read_transaction_v1".into(),
            account_count: 0,
            binding_count: 0,
            accounts: vec![],
            bindings: vec![],
        };
        s.source_snapshot_digest = s.computed_digest().unwrap();
        s
    }

    fn make_policy(
        id: &WorldIdentity,
        generation: u64,
        epoch: u64,
        issuer: u8,
    ) -> ParticipantEntryPolicyV1 {
        ParticipantEntryPolicyV1 {
            api_rev: 1,
            world_id: id.world_id.clone(),
            genesis_digest: id.genesis_digest.clone(),
            identity_namespace: GameIdentityNamespaceV1 {
                service_id: "stage-s1-id".into(),
                environment_id: "b1".into(),
                instance_epoch: DecimalU64(epoch),
            },
            issuer_public_key: pub_hex(issuer),
            generation,
            max_grant_ticks: 256,
            max_participants: 32,
            registry_complete: true,
            enabled: true,
        }
    }

    fn register_req(
        pol: &ParticipantEntryPolicyV1,
        acct: &str,
        owner_seed: u8,
        issuer_seed: u8,
        tick: u64,
    ) -> (
        SignedReadRequest<GameParticipantRegisterV1>,
        SignedReadRequest<GameParticipantAdmissionV1>,
    ) {
        let reg = GameParticipantRegisterV1 {
            api_rev: 1,
            client_operation_id: format!("op-{acct}"),
            identity_namespace: pol.identity_namespace.clone(),
            account_id: acct.into(),
            world_id: pol.world_id.clone(),
            genesis_digest: pol.genesis_digest.clone(),
            owner_public_key: pub_hex(owner_seed),
            owner_key_version: DecimalU64(1),
        };
        let adm = GameParticipantAdmissionV1 {
            api_rev: 1,
            business_digest: business_digest(&reg).unwrap(),
            identity_namespace: pol.identity_namespace.clone(),
            account_id: acct.into(),
            world_id: pol.world_id.clone(),
            genesis_digest: pol.genesis_digest.clone(),
            owner_public_key: reg.owner_public_key.clone(),
            branch_id: "main".into(),
            reorg_epoch: DecimalU64(0),
            policy_generation: DecimalU64(pol.generation),
            valid_from_tick: DecimalU64(tick),
            valid_until_tick: DecimalU64(tick + 16),
        };
        (
            sign_read_request(
                GAME_PARTICIPANT_REGISTER_DOMAIN,
                reg,
                &hex::encode([owner_seed; 32]),
            )
            .unwrap(),
            sign_read_request(
                GAME_PARTICIPANT_ADMISSION_DOMAIN,
                adm,
                &hex::encode([issuer_seed; 32]),
            )
            .unwrap(),
        )
    }

    fn run_cli(args: &[&str]) -> Result<(), String> {
        crate::identity_receipt::dispatch(args.iter().copied()).expect("dispatched")
    }

    #[allow(clippy::too_many_arguments)]
    fn execute_policy_flow(
        out: &Path,
        tag: &str,
        id: &WorldIdentity,
        source: GovernedPolicyWorldSourceV1,
        epoch: u64,
        generation: u64,
        issuer_key: &Path,
        issuer_seed: u8,
        gov_map: &Path,
        entries: &Path,
    ) -> (ParticipantEntryPolicyV1, PathBuf, PathBuf) {
        let icfg = out.join(format!("icfg-{tag}.json"));
        let head = out.join(format!("head-{tag}.json"));
        write_json(
            &icfg,
            &GovernedInspectConfigV1 {
                world: id.clone(),
                source: source.clone(),
                world_identity_scope: "s1-scope".into(),
            },
        );
        run_cli(&[
            "participant-policy",
            "inspect-head",
            "--config",
            icfg.to_str().unwrap(),
            "--output",
            head.to_str().unwrap(),
        ])
        .unwrap();
        let cfg = out.join(format!("cfg-{tag}.json"));
        let prep = out.join(format!("prep-{tag}.json"));
        write_json(
            &cfg,
            &GovernedPolicyConfigV1 {
                world: id.clone(),
                source,
                expected_head: read_private_json(&head).unwrap(),
                finality_epoch_id: 0,
                world_identity_scope: "s1-scope".into(),
                proposal_author: None,
            },
        );
        run_cli(&[
            "participant-policy",
            "prepare",
            "--config",
            cfg.to_str().unwrap(),
            "--output",
            prep.to_str().unwrap(),
        ])
        .unwrap();
        let snap = out.join(format!("idsnap-{tag}.json"));
        write_json(&snap, &make_snapshot(epoch));
        let pol_val = make_policy(id, generation, epoch, issuer_seed);
        let pol = out.join(format!("pol-{tag}.json"));
        write_json(&pol, &pol_val);
        let bundle = out.join(format!("bundle-{tag}.json"));
        run_cli(&[
            "participant-policy",
            "finalize",
            "--config",
            cfg.to_str().unwrap(),
            "--prepared",
            prep.to_str().unwrap(),
            "--identity-snapshot",
            snap.to_str().unwrap(),
            "--policy",
            pol.to_str().unwrap(),
            "--entries",
            entries.to_str().unwrap(),
            "--issuer-key",
            issuer_key.to_str().unwrap(),
            "--governor-keys",
            gov_map.to_str().unwrap(),
            "--output",
            bundle.to_str().unwrap(),
        ])
        .unwrap();
        let (os, oj) = (
            out.join(format!("{tag}.s.cbor")),
            out.join(format!("{tag}.j.cbor")),
        );
        run_cli(&[
            "participant-policy",
            "apply-boundary",
            "--config",
            cfg.to_str().unwrap(),
            "--bundle",
            bundle.to_str().unwrap(),
            "--output-snapshot",
            os.to_str().unwrap(),
            "--output-journal",
            oj.to_str().unwrap(),
        ])
        .unwrap();
        (pol_val, os, oj)
    }

    #[test]
    fn cli_installs_rotates_rejects_violations_and_preserves_stage_s1_participants() {
        let tmp = TempPrivateDir::new("e2e");
        let (src, keys, out) = (tmp.sub("src"), tmp.sub("keys"), tmp.sub("out"));
        let (world, id) = base_world();
        let (s0, j0) = write_cbor_world(&src, "g0", &world);
        for (name, seed) in [
            ("gov-a", 41u8),
            ("gov-b", 42u8),
            ("iss1", 61u8),
            ("iss2", 62u8),
        ] {
            write_priv(&keys.join(name), &[seed; 32]);
        }
        let gov_map = out.join("gov.json");
        write_json(
            &gov_map,
            &BTreeMap::from([("gov-a", keys.join("gov-a")), ("gov-b", keys.join("gov-b"))]),
        );
        let empty = out.join("empty.json");
        write_json(&empty, &Vec::<serde_json::Value>::new());

        let (pol1, s1, j1) = execute_policy_flow(
            &out,
            "g1",
            &id,
            GovernedPolicyWorldSourceV1::CborBoundary {
                lock_directory: src.clone(),
                snapshot_file: s0,
                journal_file: j0,
            },
            1,
            1,
            &keys.join("iss1"),
            61,
            &gov_map,
            &empty,
        );
        // Output inside source dir, 1-of-2 quorum, and unbacked migration entry must all reject.
        assert!(
            run_cli(&[
                "participant-policy",
                "inspect-head",
                "--config",
                out.join("icfg-g1.json").to_str().unwrap(),
                "--output",
                src.join("bad.json").to_str().unwrap()
            ])
            .unwrap_err()
            .contains("outside original")
        );
        let one_gov = out.join("one-gov.json");
        write_json(&one_gov, &BTreeMap::from([("gov-a", keys.join("gov-a"))]));
        assert!(
            !run_cli(&[
                "participant-policy",
                "finalize",
                "--config",
                out.join("cfg-g1.json").to_str().unwrap(),
                "--prepared",
                out.join("prep-g1.json").to_str().unwrap(),
                "--identity-snapshot",
                out.join("idsnap-g1.json").to_str().unwrap(),
                "--policy",
                out.join("pol-g1.json").to_str().unwrap(),
                "--entries",
                empty.to_str().unwrap(),
                "--issuer-key",
                keys.join("iss1").to_str().unwrap(),
                "--governor-keys",
                one_gov.to_str().unwrap(),
                "--output",
                out.join("bad1.json").to_str().unwrap()
            ])
            .unwrap_err()
            .is_empty()
        );
        let (ureg, _) = register_req(&pol1, "ghost", 81, 61, 0);
        let unbacked = out.join("unbacked.json");
        write_json(
            &unbacked,
            &vec![
                sign_read_request(
                    PARTICIPANT_MIGRATION_OWNER_DOMAIN,
                    ParticipantMigrationBindingV1 {
                        registration: ureg.request,
                        agent_id: "participant:ghost".into(),
                        owner_binding: "blake3:ghost".into(),
                        owner_generation: 1,
                    },
                    &hex::encode([81u8; 32]),
                )
                .unwrap(),
            ],
        );
        assert!(
            run_cli(&[
                "participant-policy",
                "finalize",
                "--config",
                out.join("cfg-g1.json").to_str().unwrap(),
                "--prepared",
                out.join("prep-g1.json").to_str().unwrap(),
                "--identity-snapshot",
                out.join("idsnap-g1.json").to_str().unwrap(),
                "--policy",
                out.join("pol-g1.json").to_str().unwrap(),
                "--entries",
                unbacked.to_str().unwrap(),
                "--issuer-key",
                keys.join("iss1").to_str().unwrap(),
                "--governor-keys",
                gov_map.to_str().unwrap(),
                "--output",
                out.join("bad2.json").to_str().unwrap()
            ])
            .unwrap_err()
            .contains("absent from the complete identity snapshot")
        );

        let mut w1 = restore_cbor_world(&s1, &j1);
        assert!(
            w1.capability_revocation_state()
                .participants
                .devlocal_policy_history
                .is_empty()
        );
        InitialWorldClosure::from_existing_world(
            &w1,
            &FormalWorldIdentityV1 {
                chain_id: id.world_id.clone(),
                world_id: id.world_id.clone(),
                genesis_digest: id.genesis_digest.clone(),
            },
            &ReleaseSecurityPolicy::production_hardened(),
        )
        .expect("Stage S1 closure");
        let (o1, a1) = register_req(&pol1, "acct-1", 81, 61, w1.state().time);
        let rec1 = w1
            .apply_participant_registration(&o1, &a1, "main", 0)
            .unwrap();

        let src2 = tmp.sub("src2");
        let (s1b, j1b) = write_cbor_world(&src2, "g1b", &w1);
        let (pol2, s2, j2) = execute_policy_flow(
            &out,
            "g2",
            &id,
            GovernedPolicyWorldSourceV1::CborBoundary {
                lock_directory: src2,
                snapshot_file: s1b,
                journal_file: j1b,
            },
            2,
            2,
            &keys.join("iss2"),
            62,
            &gov_map,
            &empty,
        );
        let mut w2 = restore_cbor_world(&s2, &j2);
        assert_eq!(
            w2.capability_revocation_state()
                .participants
                .policy_history
                .len(),
            2
        );
        assert_eq!(
            w2.capability_revocation_state()
                .participants
                .bindings
                .values()
                .find(|r| r.account_id == "acct-1"),
            Some(&rec1)
        );
        let (so, sa) = register_req(&pol1, "stale", 82, 61, w2.state().time);
        assert!(
            !w2.apply_participant_registration(&so, &sa, "main", 0)
                .unwrap_err()
                .is_empty()
        );
        let (o2, a2) = register_req(&pol2, "acct-2", 83, 62, w2.state().time);
        w2.apply_participant_registration(&o2, &a2, "main", 0)
            .expect("register acct-2 under gen2");
    }
}
