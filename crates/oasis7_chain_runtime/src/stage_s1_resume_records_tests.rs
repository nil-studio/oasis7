use super::*;
use oasis7_client_api::orthogonal_response::{MAX_RESUME_RECORDS, ResumeResult};
use oasis7_proto::memory_budget::ReservedValue;

fn resume(
    host: &mut Fixture,
    frames: u64,
) -> Result<(u64, ReservedValue<ResumeResult>), HostAdmissionError> {
    let mut io = quota();
    // The entire WAL scan shares one decoder. Fund one decode per physical
    // original independently of the deliberately short WAL frame allowance.
    let originals = MAX_RESUME_RECORDS as u64 + 1;
    let mut decode = work(originals * (2 << 20));
    decode.visits_remaining *= originals;
    let mut ctx = ControlPageContext::new(&host.memory, &mut io, decode, 1000, no_stop).unwrap();
    let fence = WalFence::Local(&host.lock);
    host.owner
        .qualify_intent_parent(fence, &mut ctx)?
        .read_resume_records(
            ACTOR,
            EPOCH,
            WalFence::Local(&host.lock),
            &mut AnchorRecoveryWork {
                frames,
                metadata_ops: 256,
                bytes: 8 << 20,
            },
            HISTORY_LIMITS,
            &mut ctx,
        )
}

#[test]
fn resume_only_retains_the_latest_window_and_releases_the_record_credit() {
    let mut host = Fixture::new();
    let mut ledger = [0; 32];
    let count = MAX_RESUME_RECORDS as u64 + 1;
    let mut receipts = Vec::new();
    for seq in 1..=count {
        let wire = host.encoded(host.world, seq, count, "signed");
        let (receipt, next) = commit_original(&mut host, seq, seq, &wire, ledger, 0);
        host.record_watermark(seq, seq, receipt.receipt_hash);
        ledger = next;
        receipts.push(receipt);
    }
    let baseline = host.memory.used();
    assert!(matches!(
        resume(&mut host, count - 1),
        Err(HostAdmissionError::Persistence(error)) if error.to_string() == "WAL recovery work exhausted"
    ));
    assert!(!host.owner.writer.is_poisoned());
    assert_eq!(host.memory.used(), baseline);
    let (tick, result) = resume(&mut host, count).unwrap();
    assert_eq!(tick, count);
    assert_eq!(result.last_committed_seq.unwrap().get(), count);
    assert_eq!(result.records, receipts[1..]);
    assert_eq!(result.records.capacity(), MAX_RESUME_RECORDS);
    assert!(result.uses_budget(&host.memory));
    assert_eq!(
        host.memory.used() - baseline,
        size_of::<ResumeResult>() + MAX_RESUME_RECORDS * size_of::<IntentReceipt>()
    );
    drop(result);
    assert_eq!(host.memory.used(), baseline);
}

#[test]
fn resume_rejects_a_bad_suffix_or_an_inconsistent_watermark() {
    for case in ["duplicate", "link", "hash", "wire"] {
        let mut host = Fixture::new();
        let first = host.encoded(host.world, 1, 4, "first");
        let second = host.encoded(host.world, 2, 4, "second");
        let (receipt, ledger) = commit_original(&mut host, 1, 1, &first, [0; 32], 0);
        host.record_watermark(1, 1, receipt.receipt_hash);
        let seq = if case == "duplicate" { 1 } else { 2 };
        let wire = if matches!(case, "duplicate" | "wire") {
            &first
        } else {
            &second
        };
        let parent = if case == "link" { [0xff; 32] } else { ledger };
        let (head, _) = commit_original(&mut host, 2, seq, wire, parent, 0);
        if seq == 2 {
            host.record_watermark(
                2,
                2,
                if case == "hash" {
                    [0xff; 32]
                } else {
                    head.receipt_hash
                },
            );
        } else {
            host.owner.watermark_tick = 2;
        }
        let before = host.memory.used();
        assert!(
            matches!(resume(&mut host, 2),
                Err(HostAdmissionError::Persistence(error)) if error.kind() == std::io::ErrorKind::InvalidData
            ),
            "{case}"
        );
        assert!(host.owner.writer.is_poisoned());
        assert_eq!(host.memory.used(), before);
    }
}
