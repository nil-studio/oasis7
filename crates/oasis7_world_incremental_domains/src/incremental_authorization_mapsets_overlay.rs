use super::*;
use crate::{
    incremental_field_overlay::{WorldFieldOverlayContextV1, WorldFieldOverlayErrorV1},
    incremental_sparse_table::{
        GroupedOverlayMutationV1, mutate_overlay_grouped_entry_v1, read_overlay_grouped_entry_v1,
    },
};
use oasis7_formal_protocol::incremental_execution::{ExecutionFence, PreparedGuard};

pub fn read_authorization_membership_overlay_v1<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
>(
    field: AuthorizationMapSetFieldV1,
    subject: &str,
    member: &str,
    context: &mut WorldFieldOverlayContextV1<'_, '_, '_, M, R, E, C>,
) -> Result<AuthorizationMembershipV1, WorldFieldOverlayErrorV1> {
    read_overlay_grouped_entry_v1(field, subject, member, context)
}

#[derive(Debug, Clone, Copy)]
pub struct AuthorizationMembershipChangeV1<'a> {
    pub subject: &'a str,
    pub member: &'a str,
    pub expected: AuthorizationMembershipV1,
    pub after: bool,
    pub create_group: bool,
    pub field: AuthorizationMapSetFieldV1,
}

/// Original owner chooses final permission or role; this does not grant authority.
pub fn change_authorization_membership_overlay_v1<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
    W: ValueNodeWriter,
    CW: FnMut() -> bool,
>(
    change: AuthorizationMembershipChangeV1<'_>,
    context: &mut WorldFieldOverlayContextV1<'_, '_, '_, M, R, E, C>,
    write: &mut MemberRecordWriteContext<'_, W, CW>,
    guard: &PreparedGuard,
    live: &ExecutionFence,
) -> Result<u8, WorldFieldOverlayErrorV1> {
    mutate_overlay_grouped_entry_v1(
        change.field,
        GroupedOverlayMutationV1 {
            group_id: change.subject,
            member_id: change.member,
            expected: change.expected,
            after: change.after.then_some(MemberPayloadRefV1::Unit),
            create_group: change.create_group,
        },
        context,
        write,
        guard,
        live,
    )
}
