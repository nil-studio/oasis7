use super::*;

pub(super) fn factory_group_wires(request: &mut IntentEnvelope) -> [Vec<u8>; 3] {
    use oasis7_proto::orthogonal_intent::{BlobKind, BlobRef};
    let first = request.encode().unwrap();
    let session = SigningKey::from_bytes(&[90; 32]);
    let mut expired = request.clone();
    expired.client_seq = 2;
    expired.max_tick_expiry = 1;
    expired
        .blob_refs
        .push(BlobRef {
            cid: [7; 32],
            byte_len: 20,
            kind: BlobKind::Blueprint,
        })
        .unwrap();
    expired.sign(&session).unwrap();
    request.client_seq = 3;
    request.action.action_id = ACTION_BUILD_ASSEMBLER_MK1.into();
    request.sign(&session).unwrap();
    [first, expired.encode().unwrap(), request.encode().unwrap()]
}

// Operate only on the disposable child's WAL after the kernel has reaped it.
// Each failed restart must leave every WAL byte available for inspection.
pub(super) fn exercise_damage(
    wal: &Path,
    durable: &BTreeMap<PathBuf, Vec<u8>>,
    mut restart: impl FnMut() -> KillOnDrop,
) {
    let segments: Vec<_> = durable
        .iter()
        .filter(|(key, _)| key.extension().is_some_and(|ext| ext == "seg"))
        .collect();
    let [(name, bytes)] = segments.as_slice() else {
        panic!("expected one paid WAL segment");
    };
    let path = wal.join(name);
    assert_eq!(&fs::read(&path).unwrap(), *bytes);
    for truncate in [false, true] {
        let mut damaged = bytes.to_vec();
        if truncate {
            damaged.pop().unwrap();
        } else {
            *damaged.last_mut().unwrap() ^= 1;
        }
        write_segment(&path, &damaged);
        let before = wal_bytes(wal);
        let mut rejected = restart();
        drop(rejected.0.stdin.take());
        let deadline = Instant::now() + Duration::from_secs(40);
        loop {
            if let Some(status) = rejected.0.try_wait().unwrap() {
                assert!(status.success(), "recovery rejection probe {status}");
                break;
            }
            assert!(Instant::now() < deadline, "corruption probe timed out");
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(wal_bytes(wal), before);
    }
    // A genuine partial next header lies strictly above the guarded group.
    // The parent compares the whole repaired WAL to the original after retry.
    let mut torn = bytes.to_vec();
    torn.extend_from_slice(b"O7W1");
    write_segment(&path, &torn);
    assert_eq!(fs::metadata(path).unwrap().len(), bytes.len() as u64 + 4);
}

fn write_segment(path: &Path, bytes: &[u8]) {
    let mut file = fs::OpenOptions::new()
        .write(true)
        .truncate(true)
        .open(path)
        .unwrap();
    file.write_all(bytes).unwrap();
    file.sync_all().unwrap();
}
