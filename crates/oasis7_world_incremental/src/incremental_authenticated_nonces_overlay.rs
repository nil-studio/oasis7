use super::*;
use crate::{
    incremental_field_overlay::{WorldFieldOverlayContextV1, WorldFieldOverlayErrorV1},
    incremental_inventory_value_read::InventoryValueReader,
    incremental_record_read_and_group_overlay::{
        GroupEntryOverlaySpecV1, change_group_entry_overlay_v1, read_group_entry_overlay_v1,
    },
    incremental_world_field_key::WorldFieldKeyV1,
};
use oasis7_formal_protocol::incremental_execution::{ExecutionFence, PreparedGuard};

#[derive(Clone, Copy)]
struct NonceOverlaySpec;

impl GroupEntryOverlaySpecV1 for NonceOverlaySpec {
    type Value = AuthenticatedNonceV1;
    const MISSING_METADATA: &'static str = "authenticated nonce missing metadata";
    const ORPHAN_KEY: &'static str = "authenticated nonce orphan key";
    const POOL_CLASS: &'static str = "authenticated nonce overlay pool/class";
    const EXPECTED_VALUE: &'static str = "authenticated nonce expected value";
    const MISSING_GROUP: &'static str = "authenticated nonce missing player";
    const GROUP_WRITER_KEY: &'static str = "authenticated nonce group writer key";
    const MEMBER_WRITER_KEY: &'static str = "authenticated nonce member writer key";
    const GROUP_ABSENT: Self::Value = AuthenticatedNonceV1::PlayerAbsent;
    const MEMBER_ABSENT: Self::Value = AuthenticatedNonceV1::KeyAbsent;

    fn descriptor(self) -> Result<FieldDescriptor, ValueTreeError> {
        descriptor()
    }
    fn decode_present<R: ValueNodeReader, C: FnMut() -> bool>(
        self,
        root: &[u8; 32],
        member: &WorldFieldKeyV1,
        bytes: u64,
        records: &mut InventoryValueReader<'_, '_, R, C>,
    ) -> Result<Self::Value, ValueTreeError> {
        records
            .unsigned(root, member, bytes)
            .map(AuthenticatedNonceV1::Value)
    }
    fn payload_of(self, value: Self::Value) -> Option<MemberPayloadRefV1<'static>> {
        match value {
            AuthenticatedNonceV1::Value(v) => Some(MemberPayloadRefV1::U64(v)),
            _ => None,
        }
    }
}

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
    read_group_entry_overlay_v1(NonceOverlaySpec, player, public_key, context)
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
    change_group_entry_overlay_v1(
        NonceOverlaySpec,
        change.player,
        change.public_key,
        change.expected,
        change.after.map(MemberPayloadRefV1::U64),
        change.create_player,
        context,
        write,
        guard,
        live,
    )
}
