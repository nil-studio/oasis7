use super::*;
use crate::orthogonal_auth::WorldAuthority;
use crate::orthogonal_blob::{BlobProvider, TransferPool};
use crate::orthogonal_blob_read_http::{BlobReadHttp, HTTP_ADMISSION_BYTES};
use crate::orthogonal_world_fixture as fixture_world;
use ed25519_dalek::SigningKey;
use oasis7_cas::{LocalCasStore, verified_retention::INDEX_BYTES};
use oasis7_client_api::orthogonal_control::{MAX_CONTROL_BYTES, ResumeRequest};
use oasis7_client_api::{
    orthogonal_response::{ControlKind, ControlResult, ExpectedResponse, verify_response},
    world_service::sign_read_request,
};
use oasis7_proto::{
    memory_budget::MemoryBudget,
    orthogonal_intent::{SCOPE_PROJECTION_READ, SessionDelegationCert, SessionRevocation},
};
use oasis7_runtime::{CapabilityAuthorizationEvent, World};
use std::{cell::Cell, time::Duration};

struct Observed {
    world: World,
    tick: u64,
    views: Cell<usize>,
}

impl CurrentWorld for Observed {
    fn with_current<T>(
        &self,
        read: impl FnOnce(&WorldAuthority<'_>) -> crate::orthogonal_blob::Result<T>,
    ) -> crate::orthogonal_blob::Result<T> {
        self.views.set(self.views.get() + 1);
        read(&WorldAuthority::at_host_tick(&self.world, self.tick).map_err(BlobError::Authority)?)
    }
}

fn with_slot(world: World, tick: u64, run: impl FnOnce(&Observed, &Admission<'_>, &str, &str)) {
    with_reader(
        world,
        tick,
        0,
        false,
        |current, reader, _, service, secret| {
            let slot = reader.admit().unwrap();
            run(current, &slot, service, secret);
            assert!(slot.buffer(slot.test_buffer_capacity()).is_ok());
        },
    );
}

fn with_reader(
    world: World,
    tick: u64,
    extra: usize,
    mismatch: bool,
    run: impl FnOnce(&Observed, &BlobReadHttp<'_, Observed>, &MemoryBudget, &str, &str),
) {
    let signer = SigningKey::from_bytes(&[9; 32]);
    let service = hex::encode(signer.verifying_key().to_bytes());
    let secret = hex::encode(signer.to_bytes());
    let current = Observed {
        world,
        tick,
        views: Cell::new(0),
    };
    let mut identity = WorldAuthority::at_host_tick(&current.world, tick)
        .unwrap()
        .identity()
        .clone();
    if mismatch {
        identity.world_id.push_str("-different");
    }
    let mut random = [0u8; 16];
    getrandom::fill(&mut random).unwrap();
    let path = std::env::temp_dir().join(format!("o7-authority-{}", hex::encode(random)));
    let budget = MemoryBudget::new(INDEX_BYTES + HTTP_ADMISSION_BYTES + extra * 2, extra).unwrap();
    let provider = BlobProvider::create_new(
        LocalCasStore::new(&path),
        TransferPool::new(budget.clone()),
        identity,
    )
    .unwrap();
    let reader = BlobReadHttp::new(
        &provider,
        &current,
        &signer,
        service.clone(),
        Vec::new(),
        Duration::from_secs(2),
    )
    .unwrap();
    let admitted = budget.used();
    run(&current, &reader, &budget, &service, &secret);
    assert_eq!(reader.active_headers(), 0);
    assert_eq!(budget.used(), admitted);
    drop(reader);
    assert_eq!(budget.used(), INDEX_BYTES);
    drop(provider);
    std::fs::remove_dir_all(&path).unwrap();
}

fn signed(certificate: &SessionDelegationCert, seed: u8, nonce: u64) -> Vec<u8> {
    serde_json::to_vec(
        &sign_read_request(
            ControlKind::Authority.path(),
            AuthorityRequest {
                actor_pubkey: certificate.actor_id,
                world_wire_id: certificate.world_id,
                nonce: nonce.into(),
            },
            &hex::encode([seed; 32]),
        )
        .unwrap(),
    )
    .unwrap()
}

fn get(raw: &[u8], extra_headers: &str) -> Vec<u8> {
    format!(
        "GET {} HTTP/1.1\r\nHost: localhost\r\nX-Oasis7-Signed-Request: {}\r\n{extra_headers}\r\n",
        ControlKind::Authority.path(),
        hex::encode(raw),
    )
    .into_bytes()
}

#[test]
fn authority_get_returns_the_signed_current_snapshot_and_releases_exact_storage() {
    let (mut world, cert) = fixture_world::registered_world(SCOPE_PROJECTION_READ, 100);
    let mut original = signed(&cert, 7, u64::MAX);
    original.resize(MAX_CONTROL_BYTES, b' ');
    for (tick, is_active, next_epoch, next_nonce) in [(2, true, 1, 1), (3, false, 1, 2)] {
        if !is_active {
            let mut revocation = SessionRevocation {
                world_id: cert.world_id,
                actor_id: cert.actor_id,
                revoked_epoch: cert.session_epoch,
                revocation_nonce: 1,
                signature: [0; 64],
            };
            revocation.sign(&SigningKey::from_bytes(&[7; 32])).unwrap();
            fixture_world::replay(
                &mut world,
                CapabilityAuthorizationEvent::SessionDelegationRevoked {
                    revocation_bytes: revocation.encode().to_vec(),
                    host_tick: tick,
                },
            );
        }
        let world_copy = World::from_snapshot(world.snapshot(), world.journal().clone()).unwrap();
        with_slot(world_copy, tick, |current, slot, service, secret| {
            let before = current.world.snapshot();
            let paid = AUTHORITY_RESPONSE_BYTES + MAX_CONTROL_BYTES;
            let competing = slot.buffer(slot.test_buffer_capacity() - paid).unwrap();

            let wire = get(&original, "");
            assert!(wire.starts_with(AUTHORITY_GET));
            let mut input = Cursor::new(wire);
            let query = read_authority_get(&mut input, slot).unwrap();
            assert_eq!(
                usize::try_from(input.position()).unwrap(),
                input.get_ref().len()
            );
            assert_eq!(current.views.get(), 0);
            let reply = query.prepare_reply(current, service, secret).unwrap();
            assert_eq!(current.views.get(), 1);
            assert_eq!(current.world.snapshot(), before);

            // After preparation the raw signed request is no longer retained;
            // the reply still occupies its exact paid cap until it is written.
            assert!(slot.buffer(MAX_CONTROL_BYTES).is_ok());
            assert!(matches!(slot.buffer(MAX_CONTROL_BYTES + 1), Err(503)));
            let mut response = Vec::new();
            reply.write_to(&mut response).unwrap();
            assert!(slot.buffer(paid).is_ok());

            let (header, body) = std::str::from_utf8(&response)
                .unwrap()
                .split_once("\r\n\r\n")
                .unwrap();
            assert!(header.starts_with("HTTP/1.1 200 OK\r\n"));
            assert!(header.lines().any(|line| line == "Cache-Control: no-store"));
            assert!(
                header
                    .lines()
                    .any(|line| line == format!("Content-Length: {}", body.len()))
            );
            let identity = WorldAuthority::at_host_tick(&current.world, tick)
                .unwrap()
                .identity()
                .clone();
            let expected =
                ExpectedResponse::new(ControlKind::Authority, identity, service.into(), &original)
                    .unwrap();
            let verified = verify_response(&expected, body.as_bytes())
                .unwrap()
                .into_authority(cert.actor_id)
                .unwrap();
            assert_eq!(verified.payload().current_tick.get(), tick);
            let ControlResult::Authority {
                authority,
                next_registration_epoch,
                next_revocation_nonce,
                ..
            } = &verified.payload().result
            else {
                panic!("expected authority response");
            };
            let authority = authority.as_ref().unwrap();
            assert_eq!(authority.active, is_active);
            assert_eq!(authority.session_pubkey, cert.session_pubkey);
            assert_eq!(
                authority.certificate_digest,
                *blake3::hash(&cert.encode()).as_bytes()
            );
            assert_eq!(*next_registration_epoch, Some(next_epoch));
            assert_eq!(next_revocation_nonce.unwrap().get(), next_nonce);
            drop(competing);
        });
    }
}

#[test]
fn malformed_authority_reads_never_borrow_the_current_world() {
    let (world, cert) = fixture_world::registered_world(SCOPE_PROJECTION_READ, 100);
    with_slot(world, 2, |current, slot, _, _| {
        let original = signed(&cert, 7, 1);
        let mut oversized = original.clone();
        oversized.resize(MAX_CONTROL_BYTES + 1, b' ');
        let mut wrong_route = get(&original, "");
        wrong_route[0] = b'X';
        let duplicate = format!("X-Oasis7-Signed-Request: {}\r\n", hex::encode(&original));
        for (wire, status) in [
            (get(b"{", ""), 400),
            (get(&original, &duplicate), 400),
            (get(&original, "Content-Length: 1\r\n"), 400),
            (get(&original, "X-Oasis7-Session-Certificate:\r\n"), 400),
            (get(&oversized, ""), 413),
            (wrong_route, 400),
        ] {
            assert_eq!(
                read_authority_get(&mut Cursor::new(wire), slot).err(),
                Some(status),
            );
            assert_eq!(current.views.get(), 0);
            assert!(slot.buffer(slot.test_buffer_capacity()).is_ok());
        }
    });
}

#[test]
fn exhausted_authority_admission_and_an_unrelated_owner_do_not_produce_a_reply() {
    let (world, cert) = fixture_world::registered_world(SCOPE_PROJECTION_READ, 100);
    with_slot(world, 2, |current, slot, service, secret| {
        let before = current.world.snapshot();
        let original = signed(&cert, 7, 1);
        let room = slot.test_buffer_capacity();

        let competing = slot.buffer(room - MAX_CONTROL_BYTES + 1).unwrap();
        let mut input = Cursor::new(get(&original, ""));
        assert_eq!(read_authority_get(&mut input, slot).err(), Some(503));
        assert_eq!(current.views.get(), 0);
        drop(competing);
        assert!(slot.buffer(room).is_ok());

        let competing = slot
            .buffer(room - AUTHORITY_RESPONSE_BYTES - MAX_CONTROL_BYTES + 1)
            .unwrap();
        let query = read_authority_get(&mut Cursor::new(get(&original, "")), slot).unwrap();
        assert_eq!(current.views.get(), 0);
        assert_eq!(
            query.prepare_reply(current, service, secret).err(),
            Some(503)
        );
        assert_eq!(current.views.get(), 0);
        drop(competing);
        assert!(slot.buffer(room).is_ok());

        let unrelated_owner = signed(&cert, 8, 1);
        assert_eq!(
            read_authority_get(&mut Cursor::new(get(&unrelated_owner, "")), slot)
                .unwrap()
                .prepare_reply(current, service, secret)
                .err(),
            Some(403),
        );
        assert_eq!(current.views.get(), 1);
        assert_eq!(current.world.snapshot(), before);
    });
}

#[test]
fn resume_get_retains_both_originals_and_requires_the_current_session() {
    let (world, cert) = fixture_world::registered_world(SCOPE_PROJECTION_READ, 100);
    let sign = |seed: u8| {
        serde_json::to_vec(
            &sign_read_request(
                ControlKind::Resume.path(),
                ResumeRequest {
                    actor_pubkey: cert.actor_id,
                    world_wire_id: cert.world_id,
                    session_epoch: cert.session_epoch,
                    requested_session_epoch: cert.session_epoch,
                    nonce: 1u64.into(),
                },
                &hex::encode([seed; 32]),
            )
            .unwrap(),
        )
        .unwrap()
    };
    let mut raw = sign(8);
    raw.resize(MAX_CONTROL_BYTES, b' ');
    let certificate = hex::encode(cert.encode());
    let header = format!("X-Oasis7-Session-Certificate: {certificate}\r\n");
    let wire = |body: &[u8], extra: &str| {
        format!(
            "GET {} HTTP/1.1\r\nHost: localhost\r\nX-Oasis7-Signed-Request: {}\r\n{extra}\r\n",
            ControlKind::Resume.path(),
            hex::encode(body)
        )
    };
    with_slot(world, 2, |current, slot, _, _| {
        let read = |data: String| read_resume_get(&mut Cursor::new(data.into_bytes()), slot);
        let room = slot.test_buffer_capacity();
        let authority = WorldAuthority::at_host_tick(&current.world, current.tick).unwrap();
        let valid = String::from_utf8(sign(8)).unwrap();
        for invalid in [
            format!("{}{{}}", valid),
            valid.replacen('{', r#"{"signature_hex":"", "#, 1),
            valid.replacen('{', r#"{"extra":1,"#, 1),
            valid.replacen(r#""nonce":"#, r#""nonce":"1","nonce":"#, 1),
            format!(r#"{{"request":[{}0]}}"#, "0,".repeat(2000)),
        ] {
            assert!(invalid.len() <= MAX_CONTROL_BYTES);
            assert_eq!(read(wire(invalid.as_bytes(), &header)).err(), Some(400));
            assert!(
                authority
                    .authorize_resume_original(invalid.as_bytes(), &cert.encode())
                    .is_err()
            );
            assert!(slot.buffer(room).is_ok());
        }
        let held = slot.buffer(room - MAX_CONTROL_BYTES - 256 + 1).unwrap();
        assert_eq!(read(wire(&raw, &header)).err(), Some(503));
        drop(held);
        let query = read(wire(&raw, &header)).unwrap();
        assert!(matches!(
            slot.buffer(room - MAX_CONTROL_BYTES - 256 + 1),
            Err(503)
        ));
        assert_eq!(
            query.authorize(&authority).unwrap().original(),
            raw.as_slice()
        );
        drop(query);
        assert_eq!(
            read(wire(&sign(7), &header))
                .unwrap()
                .authorize(&authority)
                .err(),
            Some(403)
        );
        for (data, status) in [
            (wire(&raw, ""), 400),
            (wire(&raw, &header.repeat(2)), 400),
            (wire(&raw, &header.to_uppercase()), 400),
            (wire(&raw, "X-Oasis7-Session-Certificate: 00\r\n"), 400),
            (wire(&raw, &format!("{header}Content-Length: 1\r\n")), 400),
            (wire(&raw, &header).replace("resume ", "resume?x=1 "), 400),
            (wire(b"{", &header), 400),
            (wire(&[b' '; MAX_CONTROL_BYTES + 1], &header), 413),
        ] {
            assert_eq!(read(data).err(), Some(status));
            assert!(slot.buffer(room).is_ok());
        }
    });
}

#[test]
fn resume_reply_holds_same_pool_credit_until_write_failure_success_or_drop() {
    use oasis7_client_api::orthogonal_response::MAX_RESPONSE_BYTES as CAP;
    use oasis7_proto::memory_budget::MemoryClass;
    let (world, cert) = fixture_world::registered_world(SCOPE_PROJECTION_READ, 100);
    let raw = serde_json::to_vec(
        &sign_read_request(
            ControlKind::Resume.path(),
            ResumeRequest {
                actor_pubkey: cert.actor_id,
                world_wire_id: cert.world_id,
                session_epoch: cert.session_epoch,
                requested_session_epoch: cert.session_epoch,
                nonce: 1u64.into(),
            },
            &hex::encode([8; 32]),
        )
        .unwrap(),
    )
    .unwrap();
    let wire = format!(
        "GET {} HTTP/1.1\r\nHost: localhost\r\nX-Oasis7-Session-Certificate: {}\r\nX-Oasis7-Signed-Request: {}\r\n\r\n",
        ControlKind::Resume.path(),
        hex::encode(cert.encode()),
        hex::encode(&raw)
    );
    let copy = World::from_snapshot(world.snapshot(), world.journal().clone()).unwrap();
    with_reader(copy, 2, CAP, true, |_, reader, _, _, _| {
        assert_eq!(
            reader
                .prepare_native_resume(&mut wire.as_bytes(), |_, _| panic!("wrong world"))
                .err(),
            Some(403)
        );
    });
    with_reader(world, 2, CAP, false, |current, reader, pool, _, _| {
        let baseline = pool.used();
        let prepare = |length| {
            reader.prepare_native_resume(&mut wire.as_bytes(), |verified, body| {
                assert_eq!(verified.original(), raw);
                assert_eq!(reader.active_headers(), 1);
                assert_eq!(body.len(), CAP);
                assert_eq!(pool.used(), baseline + CAP);
                body[..2].copy_from_slice(b"{}");
                Ok(length)
            })
        };
        let held = pool.reserve_ordinary(1).unwrap();
        assert!(pool.reserve(CAP, MemoryClass::Recovery).is_ok());
        assert_eq!(
            reader
                .prepare_native_resume(&mut wire.as_bytes(), |_, _| panic!("no ordinary budget"))
                .err(),
            Some(429)
        );
        drop(held);
        assert_eq!(prepare(0).err(), Some(503));
        assert_eq!(prepare(CAP + 1).err(), Some(503));
        assert_eq!(
            reader
                .prepare_native_resume(&mut wire.as_bytes(), |_, _| Err(429))
                .err(),
            Some(429)
        );
        assert_eq!(pool.used(), baseline);
        assert_eq!(reader.active_headers(), 0);
        for case in 0..3 {
            let reply = prepare(2).unwrap();
            assert_eq!(pool.used(), baseline + CAP);
            assert_eq!(reader.active_headers(), 1);
            match case {
                0 => drop(reply),
                1 => {
                    let mut partial = [0; 17];
                    assert!(reply.write_to(&mut partial.as_mut_slice()).is_err());
                    assert!(partial.starts_with(b"HTTP/1.1 200 OK"));
                }
                _ => {
                    let mut out = Vec::new();
                    reply.write_to(&mut out).unwrap();
                    let out = String::from_utf8(out).unwrap();
                    assert!(out.contains("Cache-Control: no-store\r\nContent-Length: 2\r\n"));
                    assert!(out.ends_with("Connection: close\r\n\r\n{}"));
                }
            }
            assert_eq!(pool.used(), baseline);
            assert_eq!(reader.active_headers(), 0);
        }
        let slots: Vec<_> = (0..8).map(|_| reader.admit().unwrap()).collect();
        let views = current.views.get();
        let mut input = wire.as_bytes();
        assert_eq!(
            reader
                .prepare_native_resume(&mut input, |_, _| panic!("no slot"))
                .err(),
            Some(429)
        );
        assert_eq!(input.len(), wire.len());
        assert_eq!(current.views.get(), views);
        drop(slots);
    });
}
