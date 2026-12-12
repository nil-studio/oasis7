//! Add native expiry originals after the actual paired field contribution.
use super::{
    fields::WrittenExpiryFields,
    json_image::{admit_json_render, retain_json_image},
    originals::PaidCognitionOriginals,
};
use crate::world::{
    cognition_lifecycle_event::paid::accepted::{
        ExpiryJournalLinkRequest, PreparedExpiryJournalLinks, prepare_accepted_expiry_links,
    },
    paged_actions::PagedActionError,
};
use oasis7_formal_protocol::{
    incremental_execution::{ExecutionFence, ExecutionTransaction},
    incremental_state::{MerkleNodeReader, StatePageWriter},
    incremental_value::{ValueNodeReader, ValueTreeError},
};
use oasis7_proto::memory_budget::ReservedValue;
use oasis7_world_incremental::{
    incremental_cognition_history::{
        AcceptedCognitionHistoryViewV1, CognitionGeneratedJournalAppendRequestV1,
        CognitionHistoryCurrentBindingV1, CognitionHistoryIndexQualificationV1,
        CognitionHistoryIndexWorkV1, CognitionHistoryOriginalSinkV1,
        CognitionHistoryWriteContextV1, CognitionJournalAppendV1,
        contribute_generated_cognition_journal_append_v1,
    },
    incremental_cognition_lifecycle_qualification_v2::CognitionJournalAppendParentV2,
    incremental_cognition_proof_binding::AcceptedCognitionProofBindingV1,
    incremental_field_member::MemberRecordWriteContext,
    incremental_field_overlay::WorldFieldOverlayErrorV1,
    incremental_field_read::WorldFieldReadContextV1,
};
use oasis7_world_state::control_page_cbor::ControlPageContext;
use serde::Serialize;
use serde_json::Value;

const ORDINAL: &str = "Cognition expiry Journal original ordinal";

pub(in crate::world) struct PaidExpiryJournalAppendRequest<'a, 'source> {
    pub written: &'a WrittenExpiryFields<'a, 'source>,
    pub accepted: &'a ReservedValue<CognitionJournalAppendParentV2<'a>>,
    pub original: &'a ReservedValue<PaidCognitionOriginals<'a>>,
    pub binding: &'a ReservedValue<AcceptedCognitionProofBindingV1>,
    pub view: &'a ReservedValue<AcceptedCognitionHistoryViewV1>,
    pub current: &'a ReservedValue<CognitionHistoryCurrentBindingV1>,
    pub index: &'a ReservedValue<CognitionHistoryIndexQualificationV1>,
    pub live: &'a ExecutionFence,
    pub maximum_row: usize,
}

pub(in crate::world) enum PaidExpiryJournalAppendError {
    Runtime(PagedActionError),
    History(WorldFieldOverlayErrorV1),
}

pub(in crate::world) struct PaidExpiryJournalAppendIo<'a, 'o, O, S>
where
    O: FnMut() -> bool,
{
    pub originals: &'a mut CognitionHistoryWriteContextV1<'o, O>,
    pub sink: &'a mut S,
    pub work: &'a mut CognitionHistoryIndexWorkV1,
}

pub(in crate::world) fn contribute_paid_expiry_journal<K, M, R, E, C, W, D, O, S, X>(
    request: PaidExpiryJournalAppendRequest<'_, '_>,
    transaction: &mut ExecutionTransaction<'_, K>,
    read: &mut WorldFieldReadContextV1<'_, M, R, E, C>,
    write: &mut MemberRecordWriteContext<'_, W, D>,
    io: PaidExpiryJournalAppendIo<'_, '_, O, S>,
    control: &mut ControlPageContext<'_, X>,
) -> Result<ReservedValue<CognitionJournalAppendV1>, PaidExpiryJournalAppendError>
where
    K: MerkleNodeReader,
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
    W: StatePageWriter + ValueNodeReader,
    D: FnMut() -> bool,
    O: FnMut() -> bool,
    S: CognitionHistoryOriginalSinkV1,
    X: FnMut() -> bool,
{
    let mut history_error = None;
    let appended = request.written.with_journal_source(
        transaction,
        request.live,
        control,
        |_, expiry, tx, ctx| {
            ctx.charge_work(3, 32)?;
            if request.accepted.head_record_id() != request.current.head_record_id()
                || request.accepted.records() != request.index.record_count()
            {
                return Err(PagedActionError::Invalid(
                    "Cognition expiry Journal append parent",
                ));
            }
            let guard = tx.guard();
            let links = prepare_accepted_expiry_links(
                ExpiryJournalLinkRequest {
                    accepted: request.accepted,
                    original: request.original,
                    expiry,
                    original_binding: request.binding,
                },
                tx,
                &guard,
                request.live,
                ctx,
            )?;
            links.require_native_finality(ctx)?;
            links.validate_transaction(tx)?;
            let count = links.append_count();
            let first = request.accepted.records();
            let guard = tx.guard();
            let mut render_error = None;
            let appended = contribute_generated_cognition_journal_append_v1(
                CognitionGeneratedJournalAppendRequestV1 {
                    count,
                    render: |offset, ordinal| {
                        let rendered = render_expiry_original(
                            &links,
                            first,
                            offset,
                            ordinal,
                            request.maximum_row,
                            ctx,
                        );
                        rendered.map_err(|error| {
                            render_error = Some(error);
                            ValueTreeError::Invalid("Cognition expiry Journal render").into()
                        })
                    },
                    parent_view: request.view,
                    parent_current: request.current,
                    parent_index: request.index,
                    guard: &guard,
                    live: request.live,
                },
                tx,
                read,
                write,
                io.originals,
                io.sink,
                io.work,
            );
            if let Some(error) = render_error {
                return Err(error);
            }
            let result = appended.map_err(|error| {
                history_error = Some(error);
                PagedActionError::Invalid("Cognition expiry Journal append contribution")
            })?;
            result.ok_or(PagedActionError::Invalid(
                "Cognition expiry Journal append count",
            ))
        },
    );
    if let Some(error) = history_error {
        return Err(PaidExpiryJournalAppendError::History(error));
    }
    appended.map_err(PaidExpiryJournalAppendError::Runtime)
}

fn render_expiry_original<C: FnMut() -> bool>(
    links: &PreparedExpiryJournalLinks<'_>,
    first: u64,
    offset: usize,
    ordinal: u64,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<ReservedValue<Value>, PagedActionError> {
    ctx.charge_work(2, 0)?;
    let delta = u64::try_from(offset).map_err(|_| PagedActionError::Invalid(ORDINAL))?;
    if first.checked_add(delta) != Some(ordinal) {
        return Err(PagedActionError::Invalid(ORDINAL));
    }
    let event = links
        .event(offset)
        .ok_or(PagedActionError::Invalid(ORDINAL))?;
    render_journal_event(&event, maximum, ctx)
}

pub(in crate::world) fn render_journal_event<C: FnMut() -> bool>(
    event: &impl Serialize,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<ReservedValue<Value>, PagedActionError> {
    let fee = admit_json_render(event, maximum, ctx)?;
    let value = serde_json::to_value(event)
        .map_err(|_| PagedActionError::Invalid("Cognition expiry Journal native JSON"))?;
    retain_json_image(fee, value, ctx)
}
