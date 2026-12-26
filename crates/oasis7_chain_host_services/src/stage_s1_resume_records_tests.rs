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
fn resume_keeps_a_contiguous_retained_suffix_without_reconstructing_the_prefix() {
    let mut host = Fixture::new();
    let second = host.encoded(host.world, 2, 4, "retained");
    let (receipt, _) = commit_original(&mut host, 1, 2, &second, [0; 32], 0);
    host.record_watermark(1, 1, [9; 32]);
    host.record_watermark(1, 2, receipt.receipt_hash);
    let (tick, result) = resume(&mut host, 1).unwrap();
    assert_eq!(tick, 1);
    assert_eq!(result.last_committed_seq.unwrap().get(), 2);
    assert_eq!(result.records, [receipt]);
    assert!(!host.owner.writer.is_poisoned());
}

#[test]
fn resume_rejects_a_bad_suffix_or_an_inconsistent_watermark() {
    for case in ["duplicate", "link", "hash", "wire", "gap", "short"] {
        let mut host = Fixture::new();
        let first = host.encoded(host.world, 1, 4, "first");
        let second = host.encoded(host.world, 2, 4, "second");
        let (receipt, ledger) = commit_original(&mut host, 1, 1, &first, [0; 32], 0);
        host.record_watermark(1, 1, receipt.receipt_hash);
        let seq = match case {
            "duplicate" => 1,
            "gap" => 3,
            _ => 2,
        };
        let third = host.encoded(host.world, 3, 4, "third");
        let wire = match case {
            "duplicate" | "wire" => &first,
            "gap" => &third,
            _ => &second,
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
        } else if case == "gap" {
            host.record_watermark(2, 2, [9; 32]);
            host.record_watermark(2, 3, head.receipt_hash);
        } else {
            host.bind_fixture_tip(2);
        }
        if case == "short" {
            host.record_watermark(2, 3, [9; 32]);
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
