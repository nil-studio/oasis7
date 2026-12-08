//! Borrowed DATA from the sole prepared Runtime owner; no installation authority.
use oasis7_client_api::orthogonal_response::{AuthorityOperation, IntentReceipt};
use oasis7_formal_protocol::incremental_execution::RootSetV1;
use oasis7_proto::orthogonal_intent::BlobRefList;
use std::ops::Range;

/// Closed set of signed originals admitted to the same ordered prefix.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StageS1OriginalKind {
    Intent,
    Register,
    Revoke,
}
#[derive(Clone, Copy, Debug)]
pub struct StageS1Original<'a> {
    pub kind: StageS1OriginalKind,
    /// Complete canonical signed bytes, including their signature.
    pub bytes: &'a [u8],
}
/// Ordering supplied by the actual sole writer, independently of business time.
/// An empty slice is only meaningful when Runtime prepares an actual due tail.
pub struct StageS1OrderedOriginals<'a> {
    pub commit_tick: u64,
    pub deterministic_time_ms: u64,
    pub leader_epoch: u64,
    pub originals: &'a [StageS1Original<'a>],
}
/// Existing ACK DATA, borrowed without reconstructing a new business format.
#[derive(Clone, Copy, Debug)]
pub enum StageS1OperationReceipt<'a> {
    Intent(&'a IntentReceipt),
    Register(&'a AuthorityOperation),
    Revoke(&'a AuthorityOperation),
}
pub struct StageS1OperationCommitView<'a> {
    pub original: StageS1Original<'a>,
    pub original_digest: [u8; 32],
    pub ordinal: u32,
    pub actor_pubkey: [u8; 32],
    /// Identity epoch in the signed original. Register's receipt has this epoch;
    /// a fresh Revoke receipt has checked(original revoked epoch + 1).
    pub session_epoch: u32,
    /// Intent sequence, registration epoch, or revocation nonce, by kind.
    pub sequence_or_nonce: u64,
    /// Half-open indexes in the batch's complete original event slice.
    pub event_range: Range<usize>,
    pub actual_spend: u64,
    pub receipt: StageS1OperationReceipt<'a>,
}
/// Borrowing this view cannot publish roots or substitute for prepared ownership.
/// Host persists every field before the opaque owner may install. The Host ledger
/// is separate from both Runtime roots and authorization roots.
pub struct StageS1OriginalCommitView<'a> {
    pub commit_tick: u64,
    pub deterministic_time_ms: u64,
    pub leader_epoch: u64,
    pub parent_roots: &'a RootSetV1,
    pub next_roots: &'a RootSetV1,
    pub legacy_state_root: &'a str,
    pub legacy_authorization_root: &'a str,
    pub legacy_receipts_root: &'a str,
    pub events: &'a [crate::WorldEvent],
    pub operations: &'a [StageS1OperationCommitView<'a>],
    /// The unique autonomous suffix, disjoint from every operation event range.
    pub tail_range: Range<usize>,
    /// Actual consumed CID/length facts (at most eight), a subset of held leases.
    pub consumed: &'a BlobRefList,
}

/// Original replay metadata travels separately from its owned event rows. This
/// permits the Runtime producer to borrow the rows while validating and then
/// move the same graph into its unique prepared owner without a second copy.
pub struct StageS1OriginalReplayView<'a> {
    pub commit_tick: u64,
    pub deterministic_time_ms: u64,
    pub leader_epoch: u64,
    pub parent_roots: &'a RootSetV1,
    pub next_roots: &'a RootSetV1,
    pub legacy_state_root: &'a str,
    pub legacy_authorization_root: &'a str,
    pub legacy_receipts_root: &'a str,
    pub operations: &'a [StageS1OperationCommitView<'a>],
    pub tail_range: Range<usize>,
    pub consumed: &'a BlobRefList,
}
impl<'a> StageS1OriginalReplayView<'a> {
    /// Borrow-only complete view; neither this DATA nor the event carrier grants
    /// replay or installation permission without the actual Runtime validation.
    pub fn with_events<'b>(
        &'b self,
        events: &'b [crate::WorldEvent],
    ) -> StageS1OriginalCommitView<'b>
    where
        'a: 'b,
    {
        StageS1OriginalCommitView {
            commit_tick: self.commit_tick,
            deterministic_time_ms: self.deterministic_time_ms,
            leader_epoch: self.leader_epoch,
            parent_roots: self.parent_roots,
            next_roots: self.next_roots,
            legacy_state_root: self.legacy_state_root,
            legacy_authorization_root: self.legacy_authorization_root,
            legacy_receipts_root: self.legacy_receipts_root,
            events,
            operations: self.operations,
            tail_range: self.tail_range.clone(),
            consumed: self.consumed,
        }
    }
}
