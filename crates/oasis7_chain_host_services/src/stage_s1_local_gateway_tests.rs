//! Reopen the real five-frame writer, including a registration and revocation.
use super::*;
use crate::stage_s1_intent_classification::factory_runtime::{
    FactoryHost, local_gateway::LocalGateway, local_runtime::assets,
};
use oasis7_runtime::stage_s1_batch::FactoryProfile;

pub(in super::super) fn verify_reopened<'worker, C: FnMut() -> bool>(
    directory: &Path,
    host: &mut FactoryHost<'_>,
    profile: &dyn Fn() -> FactoryProfile<'worker>,
    certificate: &SessionDelegationCert,
    root_digest: [u8; 32],
    work: &mut AnchorRecoveryWork,
    ctx: &mut ControlPageContext<'_, C>,
) {
    let (successor, _) = successor_session(certificate);
    let world = WorldAuthority::from_session_reader(host.runtime.stage_s1_session_reader())
        .unwrap()
        .identity()
        .clone();
    let service = SigningKey::from_bytes(&[68; 32]);
    let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ED25519).unwrap();
    let leaf = rcgen::CertificateParams::new(vec!["localhost".to_owned()])
        .unwrap()
        .self_signed(&key)
        .unwrap();
    let tls = NativeTlsProfile::new(
        vec![leaf.der().clone()],
        PrivatePkcs8KeyDer::from(key.serialize_der()).into(),
        vec![b"h2".to_vec(), b"http/1.1".to_vec()],
    )
    .unwrap();
    let available = work.frames;
    let (verified, _reservation) = assets::collect(host, work, profile().original, ctx).unwrap();
    assert_eq!(available - work.frames, 5);
    assert_eq!(verified.checkpoint.commit_tick, 5);
    assert_eq!(verified.checkpoint.root_digest, root_digest);
    // The one referenced blueprint expired before admission.
    assert!(verified.references.is_empty());

    let config = || LocalGateway {
        assets_browser: &[],
        world: &world,
        store: LocalCasStore::new(directory.join("cas")),
        assets: Recovery {
            checkpoint: verified.checkpoint,
            references: verified.references.iter().copied(),
        },
        listener: TcpListener::bind("127.0.0.1:0").unwrap(),
        tls: &tls,
        authority: "localhost",
        signer: &service,
        timeout: Duration::from_secs(12),
    };
    let mut other = world.clone();
    other.genesis_digest.push('0');
    let before = ctx.memory_budget().used();
    for fault in 0..3 {
        let mut bad = config();
        match fault {
            0 => bad.world = &other,
            1 => bad.assets.checkpoint.commit_tick -= 1,
            _ => bad.assets.checkpoint.root_digest[0] ^= 1,
        }
        let err = host.with_local_gateway(profile, bad, work, ctx, |_| {
            panic!("unqualified gateway started")
        });
        match fault {
            0 => assert!(matches!(err, Err(HostAdmissionError::Unauthorized(_)))),
            _ => assert!(matches!(err, Err(HostAdmissionError::RecoveryRequired))),
        }
        assert_eq!(ctx.memory_budget().used(), before);
    }

    let config = config();
    let client = Client::new(
        config.listener.local_addr().unwrap(),
        leaf.der().to_vec(),
        world.clone(),
    );
    host.with_local_gateway(profile, config, work, ctx, |serve| {
        assert!(LocalFlockSequencer::acquire(&directory.join(WRITER_DIRECTORY)).is_err());
        thread::scope(|scope| {
            let peer = scope.spawn(|| assert_paged_authority(&client, &successor, 5, true));
            serve().unwrap();
            assert_eq!(peer.join().unwrap(), 0);
        });
    })
    .unwrap();
    assert_eq!(ctx.memory_budget().used(), before);
    assert_eq!(host.owner.writer.last_tick(), 5);
    assert_eq!(ctx.root_digest(host.runtime.roots()).unwrap(), root_digest);
}
