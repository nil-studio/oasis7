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

impl GroupEntryOverlaySpecV1 for AuthorizationMapSetFieldV1 {
    type Value = AuthorizationMembershipV1;
    const MISSING_METADATA: &'static str = "authorization MapSet missing metadata";
    const ORPHAN_KEY: &'static str = "authorization MapSet orphan key";
    const POOL_CLASS: &'static str = "authorization MapSet overlay pool/class";
    const EXPECTED_VALUE: &'static str = "authorization MapSet expected value";
    const MISSING_GROUP: &'static str = "authorization MapSet missing group";
    const GROUP_WRITER_KEY: &'static str = "authorization MapSet group writer key";
    const MEMBER_WRITER_KEY: &'static str = "authorization MapSet member writer key";
    const GROUP_ABSENT: Self::Value = AuthorizationMembershipV1::GroupAbsent;
    const MEMBER_ABSENT: Self::Value = AuthorizationMembershipV1::MemberAbsent;

    fn descriptor(self) -> Result<FieldDescriptor, ValueTreeError> {
        self.descriptor()
    }
    fn decode_present<R: ValueNodeReader, C: FnMut() -> bool>(
        self,
        root: &[u8; 32],
        member: &WorldFieldKeyV1,
        bytes: u64,
        records: &mut InventoryValueReader<'_, '_, R, C>,
    ) -> Result<Self::Value, ValueTreeError> {
        let _: [u8; 0] = records.fixed(root, member, bytes, MemberPayloadCodecV1::Unit)?;
        Ok(AuthorizationMembershipV1::Present)
    }
    fn payload_of(self, value: Self::Value) -> Option<MemberPayloadRefV1<'static>> {
        (value == AuthorizationMembershipV1::Present).then_some(MemberPayloadRefV1::Unit)
    }
}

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
    read_group_entry_overlay_v1(field, subject, member, context)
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
    change_group_entry_overlay_v1(
        change.field,
        change.subject,
        change.member,
        change.expected,
        change.after.then_some(MemberPayloadRefV1::Unit),
        change.create_group,
        context,
        write,
        guard,
        live,
    )
}
