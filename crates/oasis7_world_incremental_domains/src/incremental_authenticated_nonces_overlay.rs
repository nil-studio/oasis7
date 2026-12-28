use super::*;
use crate::{
    incremental_field_overlay::{WorldFieldOverlayContextV1, WorldFieldOverlayErrorV1},
    incremental_sparse_table::{
        GroupedOverlayMutationV1, mutate_overlay_grouped_entry_v1, read_overlay_grouped_entry_v1,
    },
};
use oasis7_formal_protocol::incremental_execution::{ExecutionFence, PreparedGuard};

pub fn read_authenticated_nonce_overlay_v1<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
>(
    player: &str,
    public_key: &str,
    context: &mut WorldFieldOverlayContextV1<'_, '_, '_, M, R, E, C>,
) -> Result<AuthenticatedNonceV1, WorldFieldOverlayErrorV1> {
    read_overlay_grouped_entry_v1(AuthenticatedNoncesTableV1, player, public_key, context)
}

#[derive(Debug, Clone, Copy)]
pub struct AuthenticatedNonceChangeV1<'a> {
    pub player: &'a str,
    pub public_key: &'a str,
    pub expected: AuthenticatedNonceV1,
    pub after: Option<u64>,
    pub create_player: bool,
}

/// Original owner chooses final membership and nonce; this does not verify auth.
pub fn change_authenticated_nonce_overlay_v1<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
    W: ValueNodeWriter,
    CW: FnMut() -> bool,
>(
    change: AuthenticatedNonceChangeV1<'_>,
    context: &mut WorldFieldOverlayContextV1<'_, '_, '_, M, R, E, C>,
    write: &mut MemberRecordWriteContext<'_, W, CW>,
    guard: &PreparedGuard,
    live: &ExecutionFence,
) -> Result<u8, WorldFieldOverlayErrorV1> {
    mutate_overlay_grouped_entry_v1(
        AuthenticatedNoncesTableV1,
        GroupedOverlayMutationV1 {
            group_id: change.player,
            member_id: change.public_key,
            expected: change.expected,
            after: change.after.map(MemberPayloadRefV1::U64),
            create_group: change.create_player,
        },
        context,
        write,
        guard,
        live,
    )
}
